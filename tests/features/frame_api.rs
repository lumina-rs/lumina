//! Tests for Frame API ergonomic methods.
//!
//! Tests `positioned_text()` and `add_render_data()` methods that allow
//! low-level users to submit quads and text together without ViewTree.

use crate::common::frame::Frame;
use crate::common::zorder::{Layer, Scene, label, mask};
use lumina::TextOverflow;
use lumina::api::{Color, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::PositionedText;
use lumina::testing::{Fuzz, compare_renders};
use lumina::{TextOutline, TextShadow};

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 200;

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
        spans: Vec::new(),
        x: 10.0,
        y: 20.0,
        z_index: 0.0,
        width: 100.0,
        height: 30.0,
        font_size: 16.0,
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
        spans: Vec::new(),
        x: 100.0,
        y: 50.0,
        z_index: 0.0,
        width: 200.0,
        height: 30.0,
        font_size: 24.0,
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
// Rendering (require GPU)
// =============================================================================

/// A context drawing text on the flat path.
fn text_context() -> HeadlessContext {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext")
}

/// What `ctx` draws for its queued text over `clear`, with no quads.
fn render_text(ctx: &mut HeadlessContext, clear: wgpu::Color) -> Frame {
    ctx.render(&[], clear).expect("frame renders");
    Frame::new(
        ctx.read_pixels().expect("read pixels"),
        TEST_WIDTH,
        TEST_HEIGHT,
    )
}

fn linear(clear: wgpu::Color) -> [f32; 3] {
    [clear.r as f32, clear.g as f32, clear.b as f32]
}

/// A frame of queued text and no quads (what `Frame::positioned_text` does
/// alone) draws its text: exactly the coverage the same line has in a frame
/// with quads, laid over the clear colour.
#[test]
#[ignore = "requires GPU backend"]
fn text_alone_in_a_frame_draws() {
    let mut ctx = text_context();
    let clear = wgpu::Color {
        r: 0.1,
        g: 0.15,
        b: 0.2,
        a: 1.0,
    };
    let text = label(
        "Floating Label",
        [50.0, 80.0, 300.0, 50.0],
        32.0,
        0.0,
        [1.0; 4],
    );

    ctx.compositor_mut()
        .queue_positioned_text(vec![text.clone()]);
    let frame = render_text(&mut ctx, clear);
    frame.capture("frame_api/positioned_text_only");

    let mask = mask(&mut ctx, &text);
    let scene = Scene::new(linear(clear), vec![Layer::text(&mask, 0.0, text.color)]);
    frame.assert_stores(2, "the text-only frame", |x, y| scene.at(x, y));
}

/// `render_to_view` with no clear colour draws over what its target holds,
/// as its quads do: text alone over a kept target lays its coverage over the
/// kept colour.
#[test]
#[ignore = "requires GPU backend"]
fn text_drawn_over_a_kept_target_keeps_it() {
    let mut ctx = text_context();
    let kept = wgpu::Color {
        r: 0.1,
        g: 0.15,
        b: 0.2,
        a: 1.0,
    };
    ctx.render(&[], kept)
        .expect("the target holds the kept colour");
    let text = label("Kept", [50.0, 80.0, 300.0, 50.0], 32.0, 0.0, [1.0; 4]);
    ctx.compositor_mut()
        .queue_positioned_text(vec![text.clone()]);
    let view = ctx.render_target().view.clone();
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    ctx.compositor_mut()
        .render_to_view(&mut encoder, &view, &[], None, 0.0, None, None)
        .expect("frame renders");
    ctx.queue().submit([encoder.finish()]);
    let frame = Frame::new(
        ctx.read_pixels().expect("read pixels"),
        TEST_WIDTH,
        TEST_HEIGHT,
    );
    frame.capture("frame_api/text_over_a_kept_target");

    let mask = mask(&mut ctx, &text);
    let scene = Scene::new(linear(kept), vec![Layer::text(&mask, 0.0, text.color)]);
    frame.assert_stores(2, "text over a kept target", |x, y| scene.at(x, y));
}

/// Text over text follows z: the white z 100 "Foreground" draws over the
/// half-transparent grey z 0 "Background" where the two overlap.
#[test]
#[ignore = "requires GPU backend"]
fn text_over_text_follows_z() {
    let mut ctx = text_context();
    let clear = wgpu::Color {
        r: 0.1,
        g: 0.1,
        b: 0.15,
        a: 1.0,
    };
    let back = label(
        "Background",
        [80.0, 90.0, 300.0, 60.0],
        48.0,
        0.0,
        [0.5, 0.5, 0.5, 0.5],
    );
    let front = label(
        "Foreground",
        [100.0, 100.0, 250.0, 50.0],
        32.0,
        100.0,
        [1.0; 4],
    );

    // Queued front first, so only z can put it on top.
    ctx.compositor_mut()
        .queue_positioned_text(vec![front.clone(), back.clone()]);
    let frame = render_text(&mut ctx, clear);
    frame.capture("frame_api/positioned_text_z_ordering");

    let [back_mask, front_mask] = [&back, &front].map(|text| mask(&mut ctx, text));
    let overlap = frame
        .coordinates()
        .filter(|&(x, y)| back_mask.at(x, y)[0] == 255 && front_mask.at(x, y)[0] == 255)
        .count();
    assert!(
        overlap > 20,
        "the lines must overlap for their order to show: {overlap} px covered by both"
    );
    let scene = Scene::new(
        linear(clear),
        vec![
            Layer::text(&back_mask, back.z_index, back.color),
            Layer::text(&front_mask, front.z_index, front.color),
        ],
    );
    frame.assert_stores(2, "the two lines", |x, y| scene.at(x, y));
}

/// A `PositionedText`'s shadow and outline reach the styled-text pipeline:
/// the lines draw byte for byte what the text builder draws for the same
/// styles, and not what they draw unstyled.
#[test]
#[ignore = "requires GPU backend"]
fn positioned_text_styles_draw_as_the_text_builder_does() {
    let mut ctx = text_context();
    let clear = wgpu::Color {
        r: 0.2,
        g: 0.3,
        b: 0.4,
        a: 1.0,
    };
    let yellow = [1.0, 0.9, 0.2, 1.0];
    let shadowed = label("Shadowed", [50.0, 60.0, 300.0, 50.0], 36.0, 0.0, [1.0; 4]);
    let outlined = label("Outlined", [50.0, 130.0, 300.0, 50.0], 36.0, 0.0, yellow);
    let styled = vec![
        PositionedText {
            shadow: Some(TextShadow::new(
                Color::linear(0.0, 0.0, 0.0, 0.7),
                [3.0, 3.0],
            )),
            ..shadowed.clone()
        },
        PositionedText {
            outline: Some(TextOutline::new(Color::BLACK, 2.0)),
            ..outlined.clone()
        },
    ];

    ctx.compositor_mut().queue_positioned_text(styled);
    let frame = render_text(&mut ctx, clear);
    frame.capture("frame_api/positioned_text_styled");

    let compositor = ctx.compositor_mut();
    compositor
        .text("Shadowed")
        .at(50.0, 60.0)
        .size(36.0)
        .line_height(36.0 * 1.2)
        .max_width(300.0)
        .color(Color::WHITE)
        .shadow([0.0, 0.0, 0.0, 0.7], [3.0, 3.0])
        .queue();
    compositor
        .text("Outlined")
        .at(50.0, 130.0)
        .size(36.0)
        .line_height(36.0 * 1.2)
        .max_width(300.0)
        .color(Color::linear(yellow[0], yellow[1], yellow[2], yellow[3]))
        .outline([0.0, 0.0, 0.0, 1.0], 2.0)
        .queue();
    let built = render_text(&mut ctx, clear);
    compare_renders(
        "frame_api/positioned_text_styled",
        &built.pixels,
        &frame.pixels,
        TEST_WIDTH,
        TEST_HEIGHT,
        Fuzz::EXACT,
    )
    .expect("positioned text draws its styles as the text builder does");

    ctx.compositor_mut()
        .queue_positioned_text(vec![shadowed, outlined]);
    let plain = render_text(&mut ctx, clear);
    for (what, rows) in [("shadow", 60..120), ("outline", 130..190)] {
        let changed = frame
            .coordinates()
            .filter(|&(x, y)| rows.contains(&y) && frame.at(x, y) != plain.at(x, y))
            .count();
        assert!(
            changed > 100,
            "the {what} must change its line: {changed} px differ from it drawn plain"
        );
    }
}
