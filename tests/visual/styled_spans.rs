//! Visual tests for styled spans (`View::rich_text`, `View::text_spans`,
//! `StyledSpan`) across plain raster, styled raster, SDF scalable, clipped,
//! flat, and RTT transformed render paths.

use crate::common::frame::Frame;
use lumina::api::text_content::{CaretInfo, SelectionInfo, TextEditInfo};
use lumina::api::{
    Color, FontWeight, Overflow, RichText, Space, SpanStyle, Style, StyledSpan, TextOverflow,
    TextSpan, View,
};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

const DARK_BG: Color = Color::rgb(18, 20, 28);

fn wgpu_color(c: Color) -> wgpu::Color {
    wgpu::Color {
        r: f64::from(c.linear_r()),
        g: f64::from(c.linear_g()),
        b: f64::from(c.linear_b()),
        a: f64::from(c.alpha()),
    }
}

fn render_view_clipped(root: View, width: u32, height: u32) -> Frame {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(width, height)).expect("harness");
    let mut tree = ViewTree::new(root).expect("tree");
    {
        let text_renderer = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(width as f32, height as f32, text_renderer)
            .expect("layout");
    }
    let scene = tree.generate_clipped_scene(&InteractionContext::new(), 0.0);
    harness.compositor_mut().queue_positioned_text(scene.text);
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu_color(DARK_BG))
        .expect("clipped render");
    Frame::new(pixels, width, height)
}

fn count_region(
    frame: &Frame,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    pred: impl Fn(u8, u8, u8) -> bool,
) -> usize {
    let mut count = 0;
    for y in y0..y1.min(frame.height) {
        for x in x0..x1.min(frame.width) {
            let [r, g, b, _] = frame.at(x, y);
            if pred(r, g, b) {
                count += 1;
            }
        }
    }
    count
}

/// Multi-color, bold, italic, and mixed-font-size spans render accurately on
/// both the plain raster lane and the styled (outline + shadow) raster lane.
#[test]
#[ignore = "requires GPU backend"]
fn styled_spans_plain_and_styled_lanes() {
    const W: u32 = 520;
    const H: u32 = 180;

    let make_rich = || {
        RichText::new()
            .colored("RED ", Color::srgb(1.0, 0.15, 0.15))
            .push(
                TextSpan::new("GREEN ").style(
                    SpanStyle::new()
                        .color(Color::srgb(0.15, 0.95, 0.25))
                        .weight(FontWeight::Bold),
                ),
            )
            .push(
                TextSpan::new("BLUE ")
                    .style(SpanStyle::new().color(Color::srgb(0.2, 0.55, 1.0)).italic()),
            )
            .push(
                TextSpan::new("BIG").style(
                    SpanStyle::new()
                        .color(Color::srgb(1.0, 0.85, 0.1))
                        .font_size(34.0)
                        .weight(FontWeight::Bold),
                ),
            )
    };

    let root = View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .padding(Space::Px(20.0))
                .column()
                .gap(Space::Px(20.0))
                .background(DARK_BG),
        )
        .child(
            View::new()
                .rich_text(make_rich())
                .font_size(22.0)
                .line_height(38.0)
                .text_color(Color::WHITE),
        )
        .child(
            View::new()
                .rich_text(make_rich())
                .font_size(22.0)
                .line_height(38.0)
                .text_color(Color::WHITE)
                .text_outline(Color::srgb(0.05, 0.05, 0.1), 1.5)
                .text_shadow(Color::srgba(0.0, 0.0, 0.0, 0.6), [2.0, 2.0]),
        );

    let frame = render_view_clipped(root, W, H);
    frame.capture("styled_spans/plain_and_styled_lanes");

    // Top row (plain raster lane): y in 15..85
    let plain_red = count_region(&frame, 0, 15, W, 85, |r, g, b| r > 170 && g < 80 && b < 80);
    let plain_green = count_region(&frame, 0, 15, W, 85, |r, g, b| g > 170 && r < 80 && b < 100);
    let plain_blue = count_region(&frame, 0, 15, W, 85, |r, _g, b| b > 180 && r < 100);
    let plain_yellow = count_region(&frame, 0, 15, W, 85, |r, g, b| r > 180 && g > 150 && b < 80);
    assert!(
        plain_red > 20,
        "plain lane missing red span pixels: {plain_red}"
    );
    assert!(
        plain_green > 20,
        "plain lane missing green span pixels: {plain_green}"
    );
    assert!(
        plain_blue > 20,
        "plain lane missing blue span pixels: {plain_blue}"
    );
    assert!(
        plain_yellow > 40,
        "plain lane missing big yellow span pixels: {plain_yellow}"
    );

    // Bottom row (styled raster lane): y in 85..170
    let styled_red = count_region(&frame, 0, 85, W, 170, |r, g, b| r > 170 && g < 80 && b < 80);
    let styled_green = count_region(&frame, 0, 85, W, 170, |r, g, b| {
        g > 170 && r < 80 && b < 100
    });
    let styled_blue = count_region(&frame, 0, 85, W, 170, |r, _g, b| b > 180 && r < 100);
    let styled_yellow = count_region(&frame, 0, 85, W, 170, |r, g, b| {
        r > 180 && g > 150 && b < 80
    });
    assert!(
        styled_red > 20,
        "styled lane missing red span pixels: {styled_red}"
    );
    assert!(
        styled_green > 20,
        "styled lane missing green span pixels: {styled_green}"
    );
    assert!(
        styled_blue > 20,
        "styled lane missing blue span pixels: {styled_blue}"
    );
    assert!(
        styled_yellow > 40,
        "styled lane missing big yellow span pixels: {styled_yellow}"
    );
}

/// Span backgrounds draw under glyphs, custom underlines & strikethroughs draw
/// over glyphs, and editable styled text with selection + caret clips cleanly
/// to its container's `clip_bounds` on both flat and clipped paths.
#[test]
#[ignore = "requires GPU backend"]
fn styled_spans_decorations_and_clip() {
    const W: u32 = 520;
    const H: u32 = 170;

    let rich_deco = RichText::new()
        .push(
            TextSpan::new("HIGHLIGHT").style(
                SpanStyle::new()
                    .color(Color::srgb(0.05, 0.05, 0.08))
                    .background(Color::srgb(1.0, 0.85, 0.15)),
            ),
        )
        .text(" ")
        .push(
            TextSpan::new("UNDERLINE").style(
                SpanStyle::new()
                    .color(Color::WHITE)
                    .underline_color(Color::srgb(0.2, 0.95, 0.95)),
            ),
        )
        .text(" ")
        .push(
            TextSpan::new("STRIKE").style(
                SpanStyle::new()
                    .color(Color::srgb(0.85, 0.85, 0.9))
                    .strikethrough_color(Color::srgb(1.0, 0.25, 0.35)),
            ),
        );

    let edit_text = "fn render() { let styled = true; // clipped overflow text }";
    let edit_spans = vec![
        StyledSpan::color(0..2, Color::srgb(0.85, 0.45, 1.0)),
        StyledSpan::new(
            3..9,
            SpanStyle::new()
                .color(Color::srgb(0.3, 0.8, 1.0))
                .underline_color(Color::srgb(0.3, 0.8, 1.0)),
        ),
        StyledSpan::new(
            18..24,
            SpanStyle::new()
                .color(Color::srgb(0.05, 0.05, 0.08))
                .background(Color::srgb(0.35, 0.95, 0.45)),
        ),
        StyledSpan::new(
            33..57,
            SpanStyle::new()
                .color(Color::srgb(1.0, 0.4, 0.4))
                .background(Color::srgb(1.0, 0.2, 0.2))
                .underline_color(Color::srgb(1.0, 0.9, 0.1)),
        ),
    ];

    let edit_info = TextEditInfo {
        caret: Some(CaretInfo {
            byte_offset: 18,
            color: Color::srgb(1.0, 1.0, 0.2),
            width: 2.0,
            corner_radius: 1.0,
            height_padding: 2.0,
        }),
        selection: Some(SelectionInfo {
            anchor: 3,
            active: 9,
            color: Color::srgba(0.2, 0.5, 1.0, 0.4),
        }),
    };

    let build_root = || {
        View::new()
            .style(
                Style::new()
                    .width(W as f32)
                    .height(H as f32)
                    .padding(Space::Px(20.0))
                    .column()
                    .gap(Space::Px(24.0))
                    .background(DARK_BG),
            )
            .child(
                View::new()
                    .rich_text(rich_deco.clone())
                    .font_size(22.0)
                    .line_height(32.0)
                    .text_color(Color::WHITE),
            )
            .child(
                // Narrow clipped box: overflow text & its red background / yellow underline
                // must be clipped off past x = 20 + 260 = 280.
                View::new()
                    .style(
                        Style::new()
                            .width(260.0)
                            .height(44.0)
                            .padding(Space::Px(6.0))
                            .background(Color::rgb(28, 32, 44))
                            .overflow(Overflow::Hidden),
                    )
                    .child(
                        View::new()
                            .text(edit_text)
                            .text_spans(edit_spans.clone())
                            .font_size(18.0)
                            .line_height(26.0)
                            .text_color(Color::WHITE)
                            .text_overflow(TextOverflow::Clip)
                            .text_edit_info(Some(edit_info.clone())),
                    ),
            )
    };

    // 1. Clipped render path (ViewTree default)
    let clipped = render_view_clipped(build_root(), W, H);
    clipped.capture("styled_spans/decorations_and_clip");

    // Yellow highlight background behind dark glyphs in top-left.
    let yellow_bg = count_region(&clipped, 15, 15, 180, 60, |r, g, b| {
        r > 200 && g > 170 && b < 80
    });
    let dark_ink_on_yellow = count_region(&clipped, 22, 22, 140, 48, |r, g, b| {
        r < 60 && g < 60 && b < 70
    });
    assert!(
        yellow_bg > 200,
        "missing yellow span background: {yellow_bg}"
    );
    assert!(
        dark_ink_on_yellow > 40,
        "glyphs should draw on top of span background, not be hidden by it: {dark_ink_on_yellow}"
    );

    // Cyan underline & red strikethrough in top row.
    let cyan_ul = count_region(&clipped, 120, 15, 360, 65, |r, g, b| {
        r < 90 && g > 180 && b > 180
    });
    let red_strike = count_region(&clipped, 250, 15, W, 65, |r, g, b| {
        r > 200 && g < 100 && b < 110
    });
    assert!(
        cyan_ul > 20,
        "missing cyan custom underline pixels: {cyan_ul}"
    );
    assert!(
        red_strike > 15,
        "missing red custom strikethrough pixels: {red_strike}"
    );

    // Green span background inside clipped edit box (x < 280), and NO red overflow past x = 290.
    let green_bg_in_box = count_region(&clipped, 20, 72, 280, 125, |r, g, b| {
        g > 180 && r < 120 && b < 140
    });
    let red_leak_outside = count_region(&clipped, 290, 72, W, 125, |r, g, b| {
        r > 120 && g < 80 && b < 80
    });
    assert!(
        green_bg_in_box > 100,
        "missing green span background in edit box: {green_bg_in_box}"
    );
    assert_eq!(
        red_leak_outside, 0,
        "clipped edit text decorations must not leak outside clip_bounds, leaked {red_leak_outside} px"
    );

    // 2. Flat render path (`HeadlessContext::render`) with clip_bounds preserved
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("headless");
    let mut tree = ViewTree::new(build_root()).expect("tree");
    {
        let tr = ctx.compositor_mut().text_renderer_mut().expect("tr");
        tree.compute_layout_with_text(W as f32, H as f32, tr)
            .expect("layout");
    }
    let scene = tree.generate_clipped_scene(&InteractionContext::new(), 0.0);
    ctx.compositor_mut().queue_positioned_text(scene.text);
    ctx.render(&[], wgpu_color(DARK_BG)).expect("flat render");
    let flat = Frame::new(ctx.read_pixels().expect("pixels"), W, H);
    let flat_yellow = count_region(&flat, 15, 15, 180, 60, |r, g, b| {
        r > 200 && g > 170 && b < 80
    });
    let flat_cyan = count_region(&flat, 120, 15, 360, 65, |r, g, b| {
        r < 90 && g > 180 && b > 180
    });
    let flat_red_leak = count_region(&flat, 290, 72, W, 125, |r, g, b| {
        r > 120 && g < 80 && b < 80
    });
    assert!(
        flat_yellow > 200,
        "flat path missing span background: {flat_yellow}"
    );
    assert!(
        flat_cyan > 20,
        "flat path missing custom underline: {flat_cyan}"
    );
    assert_eq!(
        flat_red_leak, 0,
        "flat path decorations must respect clip_bounds, leaked {flat_red_leak} px"
    );
}

/// Styled spans inside a rotated subtree render via the RTT (`rtt.rs`) path
/// with per-span colors, background highlight, and underline intact.
#[test]
#[ignore = "requires GPU backend"]
fn styled_spans_transformed_rtt() {
    const W: u32 = 380;
    const H: u32 = 160;

    let rich = RichText::new()
        .push(
            TextSpan::new("RTT ").style(
                SpanStyle::new()
                    .color(Color::srgb(0.05, 0.05, 0.08))
                    .background(Color::srgb(1.0, 0.85, 0.15))
                    .weight(FontWeight::Bold),
            ),
        )
        .push(
            TextSpan::new("ROTATED").style(
                SpanStyle::new()
                    .color(Color::srgb(0.25, 0.95, 0.5))
                    .underline_color(Color::srgb(1.0, 0.3, 0.6)),
            ),
        );

    let root = View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .padding(Space::Px(32.0))
                .background(DARK_BG),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .padding(Space::Px(14.0))
                        .background(Color::rgb(32, 36, 52))
                        .rotate_degrees(-5.0),
                )
                .child(
                    View::new()
                        .rich_text(rich)
                        .font_size(24.0)
                        .line_height(34.0)
                        .text_color(Color::WHITE),
                ),
        );

    let frame = render_view_clipped(root, W, H);
    frame.capture("styled_spans/transformed_rtt");

    let yellow_bg = count_region(&frame, 0, 0, W, H, |r, g, b| r > 200 && g > 170 && b < 80);
    let green_ink = count_region(&frame, 0, 0, W, H, |r, g, b| g > 170 && r < 110 && b < 160);
    let pink_ul = count_region(&frame, 0, 0, W, H, |r, g, b| r > 200 && g < 110 && b > 110);
    assert!(
        yellow_bg > 150,
        "RTT path missing yellow span background: {yellow_bg}"
    );
    assert!(
        green_ink > 30,
        "RTT path missing green span text: {green_ink}"
    );
    assert!(
        pink_ul > 15,
        "RTT path missing pink custom underline: {pink_ul}"
    );
}

/// Scalable SDF text lane renders per-span colors and mixed font sizes.
#[cfg(feature = "text-sdf")]
#[test]
#[ignore = "requires GPU backend"]
fn styled_spans_sdf_lane() {
    use lumina::api::FontStyle;
    const W: u32 = 460;
    const H: u32 = 120;

    let rich = RichText::new()
        .colored("SDF ", Color::srgb(1.0, 0.25, 0.25))
        .push(
            TextSpan::new("SCALABLE ").style(
                SpanStyle::new()
                    .color(Color::srgb(0.2, 0.9, 0.4))
                    .style(FontStyle::Italic),
            ),
        )
        .push(
            TextSpan::new("BIG").style(
                SpanStyle::new()
                    .color(Color::srgb(0.3, 0.65, 1.0))
                    .font_size(38.0)
                    .weight(FontWeight::Bold),
            ),
        );

    let root = View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .padding(Space::Px(20.0))
                .background(DARK_BG),
        )
        .child(
            View::new()
                .rich_text(rich)
                .font_size(22.0)
                .line_height(44.0)
                .text_color(Color::WHITE)
                .text_scalable(),
        );

    let frame = render_view_clipped(root, W, H);
    frame.capture("styled_spans/sdf_lane");

    let red = count_region(&frame, 0, 0, W, H, |r, g, b| r > 170 && g < 100 && b < 100);
    let green = count_region(&frame, 0, 0, W, H, |r, g, b| g > 170 && r < 100 && b < 120);
    let blue = count_region(&frame, 0, 0, W, H, |r, _g, b| b > 170 && r < 120);
    assert!(red > 20, "SDF lane missing red span pixels: {red}");
    assert!(green > 20, "SDF lane missing green span pixels: {green}");
    assert!(blue > 40, "SDF lane missing big blue span pixels: {blue}");
}

/// Text decorations (span backgrounds, underlines, strikethroughs) inside a
/// cached `Overflow::Scroll` container render into the scroll RTT rather than
/// the main scene: scrolled-off overscan items never bleed over a sibling top
/// header, span backgrounds stay behind glyphs, and underlines/strikethroughs
/// stay crisp on both freshly rendered and blit-served frames at 1x and 2x.
#[test]
#[ignore = "requires GPU backend"]
fn styled_spans_cached_scroll_decorations_clip_and_hidpi() {
    const LOGICAL_W: u32 = 440;
    const LOGICAL_H: u32 = 220;
    const HEADER_H: f32 = 56.0;

    let make_rich = || {
        RichText::new()
            .push(
                TextSpan::new("CODE_BG").style(
                    SpanStyle::new()
                        .color(Color::rgb(12, 14, 20))
                        .background(Color::srgb(1.0, 0.85, 0.15)),
                ),
            )
            .text("  ")
            .push(
                TextSpan::new("LINK_UL").style(
                    SpanStyle::new()
                        .color(Color::WHITE)
                        .underline_color(Color::srgb(0.1, 0.95, 0.95)),
                ),
            )
            .text("  ")
            .push(
                TextSpan::new("STRIKE").style(
                    SpanStyle::new()
                        .color(Color::rgb(210, 214, 224))
                        .strikethrough_color(Color::srgb(1.0, 0.2, 0.3)),
                ),
            )
    };

    for scale in [1.0f32, 2.0f32] {
        let pw = (LOGICAL_W as f32 * scale) as u32;
        let ph = (LOGICAL_H as f32 * scale) as u32;
        let mut cfg = HeadlessConfig::new(pw, ph).with_text();
        cfg.scale_factor = scale;
        let mut harness =
            pollster::block_on(CompositorTestHarness::with_config(cfg)).expect("harness");

        let root = View::new()
            .style(
                Style::new()
                    .width(LOGICAL_W as f32)
                    .height(LOGICAL_H as f32)
                    .column()
                    .background(DARK_BG),
            )
            .child(
                // Solid top header bar: must stay completely free of scroll decorations.
                View::new().style(
                    Style::new()
                        .width(LOGICAL_W as f32)
                        .height(HEADER_H)
                        .background(Color::rgb(14, 18, 30)),
                ),
            )
            .child(
                View::new()
                    .key("md_scroll")
                    .style(
                        Style::new()
                            .width(LOGICAL_W as f32)
                            .height(LOGICAL_H as f32 - HEADER_H)
                            .column()
                            .padding(Space::Px(12.0))
                            .gap(Space::Px(48.0))
                            .overflow(Overflow::Scroll)
                            .background(Color::rgb(22, 26, 36)),
                    )
                    // Item 0: scrolled into top overscan behind the header.
                    .child(
                        View::new()
                            .rich_text(make_rich())
                            .font_size(20.0)
                            .line_height(30.0)
                            .text_color(Color::WHITE),
                    )
                    // Item 1: scrolled into the visible scroll viewport.
                    .child(
                        View::new()
                            .rich_text(make_rich())
                            .font_size(20.0)
                            .line_height(30.0)
                            .text_color(Color::WHITE),
                    )
                    // Spacer to guarantee tall scrollable content.
                    .child(View::new().style(Style::new().width(10.0).height(400.0))),
            );

        let mut tree = ViewTree::new(root).expect("tree");
        {
            let tr = harness
                .compositor_mut()
                .text_renderer_mut()
                .expect("text renderer");
            tree.compute_layout_with_text(LOGICAL_W as f32, LOGICAL_H as f32, tr)
                .expect("layout");
        }

        // Scroll down by 54 logical px: item 0 sits in top overscan (window y ≈ 14..44,
        // overlapping the top header!) while item 1 is squarely inside y ≈ 92..122.
        tree.set_scroll_offset_by_key("md_scroll", 0.0, -54.0);
        let state = InteractionContext::new();
        let empty_cache = std::collections::HashSet::new();
        let scene1 = tree.generate_clipped_scene_with_cache(&state, 0.0, &empty_cache);
        harness.compositor_mut().queue_positioned_text(scene1.text);
        let pixels1 = harness
            .render_clipped_groups_cached(
                &scene1.quad_groups,
                wgpu_color(DARK_BG),
                1,
                &scene1.scroll_containers,
                true,
            )
            .expect("frame 1 cached render");
        let frame1 = Frame::new(pixels1, pw, ph);
        frame1.capture(&format!(
            "styled_spans/cached_scroll_{}x_fresh",
            scale as u32
        ));

        // Frame 2: small scroll nudge served directly from the cached scroll RTT
        // (zero fresh scroll quad groups).
        tree.set_scroll_offset_by_key("md_scroll", 0.0, -62.0);
        let cached_keys: std::collections::HashSet<String> =
            std::iter::once("md_scroll".to_owned()).collect();
        let scene2 = tree.generate_clipped_scene_with_cache(&state, 0.0, &cached_keys);
        assert!(
            scene2
                .quad_groups
                .iter()
                .all(|g| g.scroll_container_key.is_none()),
            "frame 2 should be blit-served from content_layer_cache"
        );
        harness.compositor_mut().queue_positioned_text(scene2.text);
        let pixels2 = harness
            .render_clipped_groups_cached(
                &scene2.quad_groups,
                wgpu_color(DARK_BG),
                1,
                &scene2.scroll_containers,
                true,
            )
            .expect("frame 2 blit render");
        let frame2 = Frame::new(pixels2, pw, ph);
        frame2.capture(&format!(
            "styled_spans/cached_scroll_{}x_blit",
            scale as u32
        ));

        let header_end_y = ((HEADER_H - 2.0) * scale) as u32;
        let scroll_start_y = ((HEADER_H + 2.0) * scale) as u32;
        let area_scale = (scale * scale) as usize;

        for (label, frame) in [("fresh", &frame1), ("blit", &frame2)] {
            // 1. Zero decoration bleed into the top header.
            let header_yellow = count_region(frame, 0, 0, pw, header_end_y, |r, g, b| {
                r > 180 && g > 140 && b < 100
            });
            let header_cyan = count_region(frame, 0, 0, pw, header_end_y, |r, g, b| {
                r < 100 && g > 160 && b > 160
            });
            let header_red = count_region(frame, 0, 0, pw, header_end_y, |r, g, b| {
                r > 180 && g < 100 && b < 110
            });
            assert_eq!(
                header_yellow + header_cyan + header_red,
                0,
                "scale={scale} {label}: scrolled-off decorations bled over header \
                 (yellow={header_yellow}, cyan={header_cyan}, red={header_red})"
            );

            // 2. Visible span background, dark ink on top of it, underline, and strikethrough.
            let yellow_bg = count_region(frame, 0, scroll_start_y, pw, ph, |r, g, b| {
                r > 200 && g > 170 && b < 80
            });
            let dark_ink = count_region(
                frame,
                (10.0 * scale) as u32,
                scroll_start_y,
                (130.0 * scale) as u32,
                ph,
                |r, g, b| r < 40 && g < 40 && b < 50 && (r != 22 || g != 26 || b != 36),
            );
            let cyan_ul = count_region(frame, 0, scroll_start_y, pw, ph, |r, g, b| {
                r < 100 && g > 170 && b > 170
            });
            let red_strike = count_region(frame, 0, scroll_start_y, pw, ph, |r, g, b| {
                r > 190 && g < 100 && b < 115
            });
            assert!(
                yellow_bg > 150 * area_scale,
                "scale={scale} {label}: missing yellow span background ({yellow_bg})"
            );
            assert!(
                dark_ink > 30 * area_scale,
                "scale={scale} {label}: glyphs must draw over span background ({dark_ink})"
            );
            assert!(
                cyan_ul > 15 * area_scale,
                "scale={scale} {label}: missing cyan underline inside scroll RTT ({cyan_ul})"
            );
            assert!(
                red_strike > 12 * area_scale,
                "scale={scale} {label}: missing red strikethrough inside scroll RTT ({red_strike})"
            );
        }
    }
}
