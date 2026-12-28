//! Color emoji rendering tests (Phase A: RGBA color atlas + color text lane).
//!
//! Verifies that COLRv0 color glyphs route to the RGBA color atlas and render
//! in true multi-color (never tinted by text RGB, honoring text opacity) across
//! flat, styled, clipped/scroll, scalable SDF, and RTT transformed-tree paths,
//! and that text-only scenes allocate zero color-atlas GPU memory.

use crate::common::colr_fixture::build_colrv0_test_font;
use crate::common::frame::Frame;
use lumina::api::{Color, FlexDirection, Overflow, Space, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::pipelines::PipelineSet;
use lumina::compositor::{Compositor, RenderRequest};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

const W: u32 = 420;
const H: u32 = 220;
const BG: wgpu::Color = wgpu::Color {
    r: 0.08,
    g: 0.09,
    b: 0.11,
    a: 1.0,
};

fn build_compositor_with_colr(ctx: &HeadlessContext, width: u32, height: u32) -> Compositor {
    let mut compositor = Compositor::builder()
        .size(width, height)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .bundled_fonts_only()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");
    let loaded = compositor
        .load_font(&build_colrv0_test_font())
        .expect("text enabled");
    assert!(
        loaded,
        "COLRv0 test fixture must load into the font collection"
    );
    compositor
}

fn render_compositor(
    compositor: &mut Compositor,
    ctx: &HeadlessContext,
    width: u32,
    height: u32,
) -> Frame {
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Color Emoji Visual Test"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ctx.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Color Emoji Visual Encoder"),
        });

    compositor
        .render(
            ctx.device(),
            ctx.queue(),
            RenderRequest::new(&mut encoder, &view, &[], BG, 0.0),
        )
        .expect("Render failed");

    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), width, height)
        .expect("readback");
    let mut copy_encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Color Emoji Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue()
        .submit([encoder.finish(), copy_encoder.finish()]);

    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("Readback failed");
    Frame::new(pixels, width, height)
}

/// Counts pixels in `rect` `(x0, y0, x1, y1)` matching a predicate.
fn count_pixels(
    frame: &Frame,
    rect: (u32, u32, u32, u32),
    pred: impl Fn([u8; 4]) -> bool,
) -> usize {
    let (x0, y0, x1, y1) = rect;
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| frame.at(x, y)))
        .filter(|&p| pred(p))
        .count()
}

fn is_yellow(p: [u8; 4]) -> bool {
    p[0] > 210 && p[1] > 160 && p[2] < 60
}

fn is_red(p: [u8; 4]) -> bool {
    p[0] > 190 && p[1] < 80 && p[2] < 80
}

fn is_blue(p: [u8; 4]) -> bool {
    p[0] < 80 && p[1] > 80 && p[2] > 200
}

fn is_white_ink(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] > 200 && p[2] > 200
}

/// Mixed Latin + COLRv0 emoji on the flat path:
/// - Latin draws in the requested ink color (white, or teal on the second line)
/// - Emoji draws all three palette colors (yellow, red, blue) untinted even
///   when the run's text color is dark teal
/// - Opacity (`alpha = 0.45`) fades the emoji proportionally
#[test]
#[ignore = "requires GPU backend"]
fn colrv0_mixed_line_untinted_and_opacity() {
    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H)))
        .expect("Failed to create headless context");
    let mut compositor = build_compositor_with_colr(&ctx, W, H);

    // Line 1: white text + full-opacity emoji
    compositor
        .text("Hi 😀 ok")
        .at(24.0, 24.0)
        .size(40.0)
        .color(Color::WHITE)
        .queue();

    // Line 2: dark teal text + emoji — emoji must NOT be tinted teal
    compositor
        .text("Tint 😀 🔥")
        .at(24.0, 92.0)
        .size(40.0)
        .color(Color::rgb(20, 120, 120))
        .queue();

    // Line 3: 45% alpha — emoji must fade proportionally
    compositor
        .text("Fade 😀")
        .at(24.0, 156.0)
        .size(40.0)
        .color(Color::rgba(255, 255, 255, 115))
        .queue();

    let frame = render_compositor(&mut compositor, &ctx, W, H);
    frame.capture("color_emoji/colrv0_mixed_lines");

    // Color atlas must have allocated and cached the color glyphs.
    let color_atlas = compositor.color_glyph_atlas().expect("text enabled");
    assert!(color_atlas.has_texture());
    assert!(color_atlas.glyph_count() >= 2);

    // Line 1: Latin white ink + yellow, red, blue emoji pixels
    let line1 = (0, 16, W, 76);
    assert!(
        count_pixels(&frame, line1, is_white_ink) > 40,
        "Latin glyphs on line 1 must draw in white"
    );
    assert!(
        count_pixels(&frame, line1, is_yellow) > 40,
        "😀 top-left yellow layer must render in yellow"
    );
    assert!(
        count_pixels(&frame, line1, is_red) > 40,
        "😀 top-right red layer must render in red"
    );
    assert!(
        count_pixels(&frame, line1, is_blue) > 40,
        "😀 bottom blue layer must render in blue"
    );

    // Line 2: emoji must stay vivid yellow/red/blue despite dark teal text color
    let line2 = (0, 84, W, 144);
    assert!(
        count_pixels(&frame, line2, is_yellow) > 40,
        "emoji must not be tinted by text RGB (yellow missing on line 2)"
    );
    assert!(
        count_pixels(&frame, line2, is_red) > 40,
        "emoji must not be tinted by text RGB (red missing on line 2)"
    );
    assert!(
        count_pixels(&frame, line2, is_blue) > 40,
        "emoji must not be tinted by text RGB (blue missing on line 2)"
    );

    // Line 3: 45% alpha fades yellow pixels below full brightness (no full yellow > 210)
    let line3 = (0, 148, W, H);
    assert_eq!(
        count_pixels(&frame, line3, is_yellow),
        0,
        "faded emoji must not emit full-brightness yellow pixels"
    );
    let faded_yellow = count_pixels(&frame, line3, |p| {
        p[0] > 110 && p[0] < 210 && p[1] > 90 && p[1] < 180 && p[2] < 100
    });
    assert!(
        faded_yellow > 40,
        "faded emoji must blend yellow at reduced opacity (found {faded_yellow} pixels)"
    );
}

/// Styled text containing emoji draws mask glyphs with outline/shadow and
/// emoji cleanly in color, and clipped/scroll + RTT paths render color emoji too.
#[test]
#[ignore = "requires GPU backend"]
fn colrv0_styled_clipped_and_rtt_paths() {
    // 1. Clipped container (clipped path) with styled text + emoji
    let clipped_root = View::new()
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .flex_direction(FlexDirection::Column)
                .gap(Space::Px(12.0))
                .padding(Space::Px(16.0))
        })
        .child(
            View::new()
                .with_style(|s| {
                    s.height(76.0)
                        .overflow(Overflow::Hidden)
                        .background(Color::rgb(26, 30, 38))
                })
                .child(
                    View::new()
                        .text("Clip 😀")
                        .font_size(38.0)
                        .text_color(Color::WHITE)
                        .text_outline(Color::rgb(25, 25, 25), 2.0),
                ),
        )
        .child(
            View::new()
                .with_style(|s| {
                    s.height(76.0)
                        .background(Color::rgb(26, 30, 38))
                        .opacity(0.95)
                })
                .child(
                    View::new()
                        .text("RTT 😀")
                        .font_size(38.0)
                        .text_color(Color::WHITE),
                ),
        );

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let loaded = harness
        .compositor_mut()
        .load_font(&build_colrv0_test_font())
        .expect("text enabled");
    assert!(loaded, "COLRv0 fixture must load");

    let mut tree = ViewTree::new(clipped_root).expect("tree");
    {
        let tr = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(W as f32, H as f32, tr)
            .expect("layout");
    }
    let scene = tree.generate_clipped_scene(&InteractionContext::new(), 0.0);
    harness.compositor_mut().queue_positioned_text(scene.text);
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, BG)
        .expect("clipped render");
    let frame = Frame::new(pixels, W, H);
    frame.capture("color_emoji/colrv0_styled_clipped_rtt");

    // Top half: clipped styled text + color emoji
    let top = (0, 0, W, H / 2);
    assert!(
        count_pixels(&frame, top, is_yellow) > 30,
        "clipped styled emoji yellow"
    );
    assert!(
        count_pixels(&frame, top, is_red) > 30,
        "clipped styled emoji red"
    );
    assert!(
        count_pixels(&frame, top, is_blue) > 30,
        "clipped styled emoji blue"
    );

    // Bottom half: transformed-tree RTT text + color emoji
    let bottom = (0, H / 2, W, H);
    assert!(
        count_pixels(&frame, bottom, is_yellow) > 30,
        "RTT emoji yellow"
    );
    assert!(count_pixels(&frame, bottom, is_red) > 30, "RTT emoji red");
    assert!(count_pixels(&frame, bottom, is_blue) > 30, "RTT emoji blue");
}

/// Scalable (SDF) text containing emoji bypasses SDF generation for the emoji
/// and renders it in full color alongside MSDF Latin glyphs.
#[cfg(feature = "text-sdf")]
#[test]
#[ignore = "requires GPU backend"]
fn colrv0_scalable_sdf_bypass() {
    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, 120)))
        .expect("Failed to create headless context");
    let mut compositor = build_compositor_with_colr(&ctx, W, 120);

    compositor
        .text("SDF 😀 ok")
        .at(24.0, 28.0)
        .size(44.0)
        .color(Color::WHITE)
        .scalable()
        .queue();

    let frame = render_compositor(&mut compositor, &ctx, W, 120);
    frame.capture("color_emoji/colrv0_scalable_sdf");

    let all = (0, 0, W, 120);
    assert!(
        count_pixels(&frame, all, is_white_ink) > 40,
        "SDF Latin white"
    );
    assert!(
        count_pixels(&frame, all, is_yellow) > 40,
        "SDF bypassed emoji yellow"
    );
    assert!(
        count_pixels(&frame, all, is_red) > 40,
        "SDF bypassed emoji red"
    );
    assert!(
        count_pixels(&frame, all, is_blue) > 40,
        "SDF bypassed emoji blue"
    );
}

/// Text-only scenes never allocate the color atlas texture or compile the
/// color text pipeline (zero idle overhead).
#[test]
#[ignore = "requires GPU backend"]
fn text_only_scene_never_allocates_color_atlas() {
    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, 100)))
        .expect("Failed to create headless context");
    let mut compositor = Compositor::builder()
        .size(W, 100)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .bundled_fonts_only()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    compositor
        .text("Plain Latin text only 12345")
        .at(20.0, 28.0)
        .size(28.0)
        .color(Color::WHITE)
        .queue();

    let frame = render_compositor(&mut compositor, &ctx, W, 100);
    assert!(count_pixels(&frame, (0, 0, W, 100), is_white_ink) > 30);

    let color_atlas = compositor.color_glyph_atlas().expect("text enabled");
    assert!(
        !color_atlas.has_texture(),
        "text-only scene must not allocate the color atlas GPU texture"
    );
    assert_eq!(color_atlas.glyph_count(), 0);
}

#[cfg(feature = "color-fonts")]
const NOTO_COLOR_EMOJI_WOFF2: &[u8] =
    include_bytes!("../fixtures/fonts/noto-color-emoji-subset.woff2");

/// Real Google Fonts Noto Color Emoji COLRv1 slice: renders multi-color vector
/// paint graphs with linear/radial gradients and composites, immune to text
/// RGB tinting and honoring text opacity.
#[cfg(feature = "color-fonts")]
#[test]
#[ignore = "requires GPU backend"]
fn colrv1_noto_color_emoji_renders_multicolor_gradients() {
    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H)))
        .expect("Failed to create headless context");
    let mut compositor = Compositor::builder()
        .size(W, H)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .bundled_fonts_only()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");
    let loaded = compositor
        .load_font(NOTO_COLOR_EMOJI_WOFF2)
        .expect("text enabled");
    assert!(loaded, "Noto Color Emoji WOFF2 must decompress and load");

    // Line 1: white Latin + iconic COLRv1 emoji (smile, fire, heart-eyes, party, star)
    compositor
        .text("Hi 😀🔥😍🎉⭐")
        .at(20.0, 22.0)
        .size(44.0)
        .color(Color::WHITE)
        .queue();

    // Line 2: dark teal Latin + COLRv1 emoji (must stay vivid untinted)
    compositor
        .text("Tint 😀🔥❤️‍🔥")
        .at(20.0, 92.0)
        .size(44.0)
        .color(Color::rgb(20, 120, 120))
        .queue();

    // Line 3: 45% alpha — COLRv1 emoji must fade cleanly
    compositor
        .text("Fade 😀🔥")
        .at(20.0, 156.0)
        .size(44.0)
        .color(Color::rgba(255, 255, 255, 115))
        .queue();

    let frame = render_compositor(&mut compositor, &ctx, W, H);
    frame.capture("color_emoji/colrv1_noto_emoji");

    let color_atlas = compositor.color_glyph_atlas().expect("text enabled");
    assert!(color_atlas.has_texture());
    assert!(color_atlas.glyph_count() >= 5);

    let line1 = (0, 14, W, 80);
    assert!(
        count_pixels(&frame, line1, is_white_ink) > 40,
        "Latin white ink"
    );
    assert!(
        count_pixels(&frame, line1, is_yellow) > 150,
        "COLRv1 yellow gradients"
    );
    assert!(
        count_pixels(&frame, line1, is_red) > 100,
        "COLRv1 red gradients"
    );

    // Line 2: untinted vivid yellow & red despite dark teal text color
    let line2 = (0, 84, W, 148);
    assert!(
        count_pixels(&frame, line2, is_yellow) > 100,
        "COLRv1 emoji must not be tinted by text RGB"
    );
    assert!(
        count_pixels(&frame, line2, is_red) > 80,
        "COLRv1 heart/fire red must not be tinted"
    );

    // Line 3: 45% alpha fades yellow pixels below full brightness
    let line3 = (0, 148, W, H);
    assert_eq!(
        count_pixels(&frame, line3, is_yellow),
        0,
        "faded COLRv1 emoji must not emit full-brightness yellow pixels"
    );
    let faded_warm = count_pixels(&frame, line3, |p| {
        p[0] > 100 && p[0] < 210 && p[1] > 70 && p[1] < 180 && p[2] < 95
    });
    assert!(
        faded_warm > 100,
        "faded COLRv1 emoji must blend warm colors at reduced opacity (found {faded_warm})"
    );
}

/// End-to-end fallback swap for emoji: starts with bundled Inter only (emoji
/// shape to Inter `.notdef` tofu and never allocate the color atlas), loads
/// the real Google Fonts COLRv1 WOFF2 slice through `load_font`, and reshapes
/// into full-color emoji.
#[cfg(feature = "color-fonts")]
#[test]
#[ignore = "requires GPU backend"]
fn colrv1_fallback_swap_tofu_to_color_emoji() {
    let w = 380;
    let h = 120;
    let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(w, h)))
        .expect("Failed to create headless context");
    let mut compositor = Compositor::builder()
        .size(w, h)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .bundled_fonts_only()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    let text = "Swap: 😀🔥 ok";

    // Before: Inter-only shapes emoji to `.notdef` (glyph_id 0) and leaves the
    // color atlas completely unallocated.
    compositor
        .text(text)
        .at(24.0, 36.0)
        .size(40.0)
        .color(Color::WHITE)
        .queue();
    let before = render_compositor(&mut compositor, &ctx, w, h);
    before.capture("color_emoji/fallback_swap_before_tofu");

    assert!(
        !compositor
            .color_glyph_atlas()
            .expect("text enabled")
            .has_texture(),
        "before emoji font loads, color atlas must stay unallocated"
    );
    assert_eq!(
        count_pixels(&before, (0, 0, w, h), is_yellow),
        0,
        "tofu before swap must have zero yellow pixels"
    );

    // Load the real Google Fonts WOFF2 COLRv1 slice (exact bytes the web
    // fallback fetches).
    let loaded = compositor
        .load_font(NOTO_COLOR_EMOJI_WOFF2)
        .expect("text enabled");
    assert!(loaded, "Noto Color Emoji WOFF2 must decompress and load");

    // After: identical queue call reshapes from Noto Color Emoji into full color.
    compositor
        .text(text)
        .at(24.0, 36.0)
        .size(40.0)
        .color(Color::WHITE)
        .queue();
    let after = render_compositor(&mut compositor, &ctx, w, h);
    after.capture("color_emoji/fallback_swap_after_color");

    let color_atlas = compositor.color_glyph_atlas().expect("text enabled");
    assert!(color_atlas.has_texture());
    assert!(color_atlas.glyph_count() >= 2);
    assert!(
        count_pixels(&after, (0, 0, w, h), is_yellow) > 100,
        "after swap, 😀/🔥 must render vivid yellow pixels"
    );
    assert!(
        count_pixels(&after, (0, 0, w, h), is_red) > 30,
        "after swap, 🔥 must render vivid red/orange pixels"
    );
}
