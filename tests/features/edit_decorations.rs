//! Tests for text edit decoration rendering (caret and selection quads).
//!
//! These tests verify that carets and selection highlights render correctly
//! when using TextEditInfo on positioned text, both in the simple render
//! path (z-sorted interleaving) and the clipped render path (separate phases).
//!
//! The clipped path bug: all quads rendered before all text, so the caret
//! (a quad) was painted over by subsequent text glyphs. The fix: edit
//! decoration quads render in a dedicated post-text pass.

use lumina::TextOverflow;
use lumina::api::text_content::{CaretInfo, SelectionInfo, TextEditInfo};
use lumina::api::{Color, Quad, Style, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{ClippedQuadGroup, PositionedText};

const TEST_WIDTH: u32 = 300;
const TEST_HEIGHT: u32 = 100;

const BG_COLOR: wgpu::Color = wgpu::Color {
    r: 0.1,
    g: 0.1,
    b: 0.1,
    a: 1.0,
};

fn dummy_view_id() -> lumina::ViewId {
    View::new().id()
}

fn make_text(text: &str, edit_info: Option<TextEditInfo>) -> PositionedText {
    PositionedText {
        view_id: dummy_view_id(),
        text: text.to_string(),
        spans: Vec::new(),
        x: 20.0,
        y: 30.0,
        z_index: 1.0,
        width: 260.0,
        height: 30.0,
        font_size: 20.0,
        line_height: 1.2,
        color: [1.0, 1.0, 1.0, 1.0],
        paper: None,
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
        rotation: 0.0,
        scroll_container_key: None,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info,
        scalable: false,
    }
}

fn caret_info(byte_offset: usize, color: Color) -> TextEditInfo {
    TextEditInfo {
        caret: Some(CaretInfo {
            byte_offset,
            color,
            width: 2.0,
            corner_radius: 1.0,
            height_padding: 2.0,
        }),
        selection: None,
    }
}

fn selection_info(anchor: usize, active: usize, sel_color: Color) -> TextEditInfo {
    TextEditInfo {
        caret: Some(CaretInfo {
            byte_offset: active,
            color: Color::WHITE,
            width: 2.0,
            corner_radius: 1.0,
            height_padding: 2.0,
        }),
        selection: Some(SelectionInfo {
            anchor,
            active,
            color: sel_color,
        }),
    }
}

/// Count pixels matching a color predicate.
fn count_pixels(pixels: &[u8], pred: impl Fn(u8, u8, u8) -> bool) -> usize {
    pixels.chunks(4).filter(|p| pred(p[0], p[1], p[2])).count()
}

/// Blue pixels: high blue, low red, low green.
fn count_blue(pixels: &[u8]) -> usize {
    count_pixels(pixels, |r, _g, b| b > 150 && r < 50)
}

/// Green-tinted pixels from selection highlight.
fn count_green(pixels: &[u8]) -> usize {
    count_pixels(pixels, |r, g, b| g > 100 && r < 80 && b < 80)
}

fn create_ctx() -> HeadlessContext {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext")
}

// =============================================================================
// Simple render path (z-sorted interleaving)
// =============================================================================

/// Caret quad renders as visible colored pixels in the simple render path.
#[test]
#[ignore = "requires GPU backend"]
fn caret_renders_in_simple_path() {
    let mut ctx = create_ctx();

    let text = vec![make_text(
        "Hello World",
        Some(caret_info(5, Color::srgb(0.0, 0.0, 1.0))),
    )];
    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&[], BG_COLOR).expect("frame renders");
    let pixels = ctx.read_pixels().unwrap();

    let blue = count_blue(&pixels);
    assert!(
        blue > 0,
        "Caret should produce visible blue pixels in simple path, got {blue}"
    );
}

/// Caret with zero alpha produces no visible caret pixels.
#[test]
#[ignore = "requires GPU backend"]
fn caret_zero_alpha_not_rendered() {
    let mut ctx = create_ctx();

    let text = vec![make_text(
        "Hello World",
        Some(caret_info(5, Color::srgba(0.0, 0.0, 1.0, 0.0))),
    )];
    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&[], BG_COLOR).expect("frame renders");
    let pixels = ctx.read_pixels().unwrap();

    let blue = count_blue(&pixels);
    assert_eq!(
        blue, 0,
        "Zero-alpha caret should produce no blue pixels, got {blue}"
    );
}

/// Selection highlight renders behind text as colored pixels.
#[test]
#[ignore = "requires GPU backend"]
fn selection_renders_in_simple_path() {
    let mut ctx = create_ctx();

    let text = vec![make_text(
        "Hello World",
        Some(selection_info(1, 5, Color::srgba(0.0, 1.0, 0.0, 0.5))),
    )];
    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&[], BG_COLOR).expect("frame renders");
    let pixels = ctx.read_pixels().unwrap();

    let green = count_green(&pixels);
    assert!(
        green > 0,
        "Selection should produce visible green pixels, got {green}"
    );
}

/// No edit_info means no decoration quads are generated.
#[test]
#[ignore = "requires GPU backend"]
fn no_edit_info_no_decoration_pixels() {
    let mut ctx = create_ctx();

    let text = vec![make_text("Hello World", None)];
    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&[], BG_COLOR).expect("frame renders");
    let pixels = ctx.read_pixels().unwrap();

    let blue = count_blue(&pixels);
    assert_eq!(
        blue, 0,
        "No edit_info should produce no caret pixels, got {blue}"
    );
}

// =============================================================================
// IME caret rect recording
// =============================================================================

/// Rendering a caret records its rectangle for IME candidate-window placement.
#[test]
#[ignore = "requires GPU backend"]
fn ime_caret_rect_recorded() {
    let mut ctx = create_ctx();

    let text = vec![make_text(
        "Hello World",
        Some(caret_info(5, Color::srgb(0.0, 0.0, 1.0))),
    )];
    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&[], BG_COLOR).expect("frame renders");

    let rect = ctx
        .compositor()
        .ime_caret_rect()
        .expect("caret rect should be recorded");
    // Byte 5 sits after "Hello": right of the text origin, on the first line.
    assert!(
        rect.x > 20.0 && rect.x < 20.0 + 260.0,
        "caret x should be inside the text box, got {}",
        rect.x
    );
    assert!(
        rect.y >= 30.0,
        "caret y should be at or below the text origin, got {}",
        rect.y
    );
    assert!(rect.height > 0.0, "caret height should be positive");
}

/// A blink-off (zero alpha) caret still records its rect: the IME anchor
/// must not vanish on blink-off frames.
#[test]
#[ignore = "requires GPU backend"]
fn ime_caret_rect_survives_blink_off() {
    let mut ctx = create_ctx();

    let text = vec![make_text(
        "Hello World",
        Some(caret_info(5, Color::srgba(0.0, 0.0, 1.0, 0.0))),
    )];
    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&[], BG_COLOR).expect("frame renders");

    assert!(
        ctx.compositor().ime_caret_rect().is_some(),
        "zero-alpha caret should still record an IME anchor rect"
    );
}

/// The recorded rect clears on the next frame without a caret — a stale
/// anchor would park the candidate window at a defocused field.
#[test]
#[ignore = "requires GPU backend"]
fn ime_caret_rect_clears_when_caret_gone() {
    let mut ctx = create_ctx();

    let with_caret = vec![make_text(
        "Hello World",
        Some(caret_info(5, Color::srgb(0.0, 0.0, 1.0))),
    )];
    ctx.compositor_mut().queue_positioned_text(with_caret);
    ctx.render(&[], BG_COLOR).expect("frame renders");
    assert!(ctx.compositor().ime_caret_rect().is_some());

    // Text still renders with edit decorations enabled, but no caret.
    let without_caret = vec![make_text(
        "Hello World",
        Some(TextEditInfo {
            caret: None,
            selection: None,
        }),
    )];
    ctx.compositor_mut().queue_positioned_text(without_caret);
    ctx.render(&[], BG_COLOR).expect("frame renders");
    assert!(
        ctx.compositor().ime_caret_rect().is_none(),
        "caret rect should clear on a frame without a caret"
    );
}

// =============================================================================
// Clipped render path (separate quad and text phases)
// =============================================================================

/// Caret quad renders in the clipped path. This was the original bug:
/// the clipped path renders all quads before all text, so the caret
/// (rendered as a quad) was painted over by subsequent text glyphs.
/// The fix: edit decoration quads render in a dedicated post-text pass.
#[test]
#[ignore = "requires GPU backend"]
fn caret_renders_in_clipped_path() {
    let mut ctx = create_ctx();

    let text = vec![make_text(
        "Hello World",
        Some(caret_info(5, Color::srgb(0.0, 0.0, 1.0))),
    )];
    ctx.compositor_mut().queue_positioned_text(text);

    let groups = vec![ClippedQuadGroup {
        filter: None,
        clip_rect: Some([0.0, 0.0, TEST_WIDTH as f32, TEST_HEIGHT as f32]),
        clip_shapes: vec![],
        alpha_mask: None,
        quads: vec![Quad {
            position: [10.0, 20.0, 0.5],
            size: [280.0, 60.0],
            style: Style::new().background(Color::srgb(0.2, 0.2, 0.2)),
            render_layer: Default::default(),
            camera: None,
        }],
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
        ..Default::default()
    }];

    let pixels = ctx
        .render_clipped_groups(&groups, BG_COLOR)
        .expect("frame renders");

    let blue = count_blue(&pixels);
    assert!(
        blue > 0,
        "Caret should be visible in clipped path (rendered after text), got {blue} blue pixels"
    );
}

/// Selection highlight renders in the clipped path.
#[test]
#[ignore = "requires GPU backend"]
fn selection_renders_in_clipped_path() {
    let mut ctx = create_ctx();

    let text = vec![make_text(
        "Hello World",
        Some(selection_info(1, 5, Color::srgba(0.0, 1.0, 0.0, 0.5))),
    )];
    ctx.compositor_mut().queue_positioned_text(text);

    let groups = vec![ClippedQuadGroup {
        filter: None,
        clip_rect: Some([0.0, 0.0, TEST_WIDTH as f32, TEST_HEIGHT as f32]),
        clip_shapes: vec![],
        alpha_mask: None,
        quads: vec![Quad {
            position: [10.0, 20.0, 0.5],
            size: [280.0, 60.0],
            style: Style::new().background(Color::srgb(0.2, 0.2, 0.2)),
            render_layer: Default::default(),
            camera: None,
        }],
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
        ..Default::default()
    }];

    let pixels = ctx
        .render_clipped_groups(&groups, BG_COLOR)
        .expect("frame renders");

    let green = count_green(&pixels);
    assert!(
        green > 0,
        "Selection should be visible in clipped path, got {green} green pixels"
    );
}
