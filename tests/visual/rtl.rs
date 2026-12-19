//! Visual tests for Phase 1 RTL support:
//! - Same-run `compare_renders` equivalence reftest comparing an RTL Flexbox +
//!   Grid scene built with logical edges (`padding_inline_start`,
//!   `margin_inline_start`, `border_inline_start`, `corner_radii_logical`)
//!   against an equivalent explicit physical LTR layout.
//! - Mixed-direction scene (RTL root with an LTR child island) checked by
//!   pixel assertions for child ordering, accent border sides, and logical
//!   corner rounding.

use crate::common::frame::Frame;
use lumina::api::{Color, Direction, GridTrack, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{Radius, Space};

const CANVAS: Color = Color::rgb(24, 24, 32);
const CARD_BG_RGB: [u8; 3] = [46, 52, 68];
const RED_RGB: [u8; 3] = [220, 76, 76];
const GREEN_RGB: [u8; 3] = [72, 188, 112];
const BLUE_RGB: [u8; 3] = [72, 144, 228];
const AMBER_RGB: [u8; 3] = [236, 174, 62];
const CARD_BG: Color = Color::rgb(CARD_BG_RGB[0], CARD_BG_RGB[1], CARD_BG_RGB[2]);
const RED: Color = Color::rgb(RED_RGB[0], RED_RGB[1], RED_RGB[2]);
const GREEN: Color = Color::rgb(GREEN_RGB[0], GREEN_RGB[1], GREEN_RGB[2]);
const BLUE: Color = Color::rgb(BLUE_RGB[0], BLUE_RGB[1], BLUE_RGB[2]);
const AMBER: Color = Color::rgb(AMBER_RGB[0], AMBER_RGB[1], AMBER_RGB[2]);

fn render_tree(width: u32, height: u32, root: View) -> Vec<u8> {
    let mut tree = ViewTree::new(root).expect("view tree");
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(width, height)).expect("harness");
    harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render")
}

fn assert_pixel_rgb(frame: &Frame, x: u32, y: u32, exp: [u8; 3], tol: u8, label: &str) {
    let actual = frame.at(x, y);
    for c in 0..3 {
        let diff = actual[c].abs_diff(exp[c]);
        assert!(
            diff <= tol,
            "{label} at ({x}, {y}): expected RGB {exp:?}, got {:?} (channel {c} diff {diff} > {tol})",
            &actual[..3]
        );
    }
}

/// Same-run reftest: an RTL Flexbox row + RTL 3-column Grid using logical
/// padding, margin, borders, and corner radii must render byte-identically to
/// the equivalent explicit physical LTR layout.
#[test]
#[ignore = "requires GPU backend"]
fn rtl_flexbox_and_grid_equivalence_reftest() {
    const W: u32 = 360;
    const H: u32 = 220;

    let rtl_scene = View::new()
        .direction(Direction::Rtl)
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .background(CANVAS)
                .column()
                .padding_block(Space::Px(16.0))
                .padding_inline_start(Space::Px(24.0))
                .padding_inline_end(Space::Px(12.0))
                .gap(Space::Px(16.0))
        })
        .children(vec![
            // RTL flex row: RED (first -> rightmost), GREEN (second), BLUE (third -> leftmost)
            View::new()
                .with_style(|s| s.row().height(80.0).gap(Space::Px(12.0)))
                .children(vec![
                    View::new().with_style(|s| {
                        s.size(80.0, 80.0)
                            .background(CARD_BG)
                            .margin_inline_start(10.0)
                            .border_inline_start(6.0, RED)
                            .corner_radii_logical(
                                Radius::Px(16.0),
                                Radius::Px(2.0),
                                Radius::Px(2.0),
                                Radius::Px(2.0),
                            )
                    }),
                    View::new().with_style(|s| {
                        s.size(80.0, 80.0)
                            .background(GREEN)
                            .border_inline_end(6.0, AMBER)
                    }),
                    View::new().with_style(|s| s.size(80.0, 80.0).background(BLUE)),
                ]),
            // RTL 3-column grid: column 1 (100px) rightmost, column 2 (80px) middle, column 3 (60px) left
            View::new()
                .with_style(|s| {
                    s.height(80.0)
                        .grid_columns([
                            GridTrack::Px(100.0),
                            GridTrack::Px(80.0),
                            GridTrack::Px(60.0),
                        ])
                        .gap(Space::Px(12.0))
                })
                .children(vec![
                    View::new().with_style(|s| {
                        s.height(80.0)
                            .background(RED)
                            .border_inline_start(6.0, AMBER)
                    }),
                    View::new().with_style(|s| s.height(80.0).background(GREEN)),
                    View::new().with_style(|s| s.height(80.0).background(BLUE)),
                ]),
        ]);

    let physical_ltr_reference = View::new()
        .direction(Direction::Ltr)
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .background(CANVAS)
                .column()
                .padding_edges(
                    Space::Px(16.0),
                    Space::Px(24.0),
                    Space::Px(16.0),
                    Space::Px(12.0),
                )
                .gap(Space::Px(16.0))
        })
        .children(vec![
            // Physical LTR equivalent of the RTL flex row:
            // flex_direction Row with JustifyContent::End and reversed child order.
            View::new()
                .with_style(|s| {
                    s.row()
                        .justify(lumina::JustifyContent::End)
                        .height(80.0)
                        .gap(Space::Px(12.0))
                })
                .children(vec![
                    View::new().with_style(|s| s.size(80.0, 80.0).background(BLUE)),
                    View::new().with_style(|s| {
                        s.size(80.0, 80.0).background(GREEN).border_left(6.0, AMBER)
                    }),
                    View::new().with_style(|s| {
                        s.size(80.0, 80.0)
                            .background(CARD_BG)
                            .margin_right(10.0)
                            .border_right(6.0, RED)
                            .corner_radii([
                                Radius::Px(2.0),
                                Radius::Px(16.0),
                                Radius::Px(2.0),
                                Radius::Px(2.0),
                            ])
                    }),
                ]),
            // Physical LTR equivalent of the RTL 3-column grid:
            // tracks aligned to the right edge in reversed column order (60, 80, 100).
            View::new()
                .with_style(|s| {
                    s.height(80.0)
                        .row()
                        .justify(lumina::JustifyContent::End)
                        .gap(Space::Px(12.0))
                })
                .children(vec![
                    View::new().with_style(|s| s.size(60.0, 80.0).background(BLUE)),
                    View::new().with_style(|s| s.size(80.0, 80.0).background(GREEN)),
                    View::new().with_style(|s| {
                        s.size(100.0, 80.0).background(RED).border_right(6.0, AMBER)
                    }),
                ]),
        ]);

    let rtl_pixels = render_tree(W, H, rtl_scene);
    let ref_pixels = render_tree(W, H, physical_ltr_reference);

    let rtl_frame = Frame::new(rtl_pixels, W, H);
    rtl_frame.capture("rtl/flexbox_and_grid_equivalence");
    compare_renders(
        "rtl_flexbox_and_grid_equivalence",
        &ref_pixels,
        &rtl_frame.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("RTL logical layout must match equivalent physical LTR render byte-for-byte");
}

/// RTL root with an LTR child island: verifies that child order and logical
/// accent borders (`border_inline_start`) flip back inside the LTR override
/// while staying mirrored in the RTL parent.
#[test]
#[ignore = "requires GPU backend"]
fn rtl_root_with_ltr_island_mixed_direction() {
    const W: u32 = 320;
    const H: u32 = 160;

    let scene = View::new()
        .direction(Direction::Rtl)
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .background(CANVAS)
                .column()
                .padding(Space::Px(16.0))
                .gap(Space::Px(16.0))
        })
        .children(vec![
            // Top row inherits RTL: first card (RED accent on RIGHT) sits on the right.
            View::new()
                .with_style(|s| s.row().height(56.0).gap(Space::Px(12.0)))
                .children(vec![
                    View::new().with_style(|s| {
                        s.size(120.0, 56.0)
                            .background(CARD_BG)
                            .border_inline_start(8.0, RED)
                    }),
                    View::new().with_style(|s| s.size(120.0, 56.0).background(BLUE)),
                ]),
            // Bottom row overrides LTR: first card (GREEN accent on LEFT) sits on the left.
            View::new()
                .direction(Direction::Ltr)
                .with_style(|s| s.row().height(56.0).gap(Space::Px(12.0)))
                .children(vec![
                    View::new().with_style(|s| {
                        s.size(120.0, 56.0)
                            .background(CARD_BG)
                            .border_inline_start(8.0, GREEN)
                    }),
                    View::new().with_style(|s| s.size(120.0, 56.0).background(AMBER)),
                ]),
        ]);

    let pixels = render_tree(W, H, scene);
    let frame = Frame::new(pixels, W, H);
    frame.capture("rtl/root_with_ltr_island");

    // Top RTL row (y in 16..72): rightmost card is at x in [184..304], RED border on right [296..304].
    assert_pixel_rgb(
        &frame,
        300,
        44,
        RED_RGB,
        2,
        "RTL card inline-start border on right",
    );
    assert_pixel_rgb(&frame, 240, 44, CARD_BG_RGB, 2, "RTL card fill on right");
    assert_pixel_rgb(&frame, 112, 44, BLUE_RGB, 2, "RTL second child to the left");

    // Bottom LTR island (y in 88..144): leftmost card is at x in [16..136], GREEN border on left [16..24].
    assert_pixel_rgb(
        &frame,
        20,
        116,
        GREEN_RGB,
        2,
        "LTR island inline-start border on left",
    );
    assert_pixel_rgb(
        &frame,
        80,
        116,
        CARD_BG_RGB,
        2,
        "LTR island card fill on left",
    );
    assert_pixel_rgb(
        &frame,
        200,
        116,
        AMBER_RGB,
        2,
        "LTR island second child to the right",
    );
}

#[cfg(feature = "text")]
fn render_tree_with_text(width: u32, height: u32, root: View) -> Frame {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(width, height)).expect("harness");
    let mut tree = ViewTree::new(root).expect("view tree");
    {
        let text_renderer = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        text_renderer.font_system_mut().db_mut().load_system_fonts();
        tree.compute_layout_with_text(width as f32, height as f32, text_renderer)
            .expect("layout");
    }
    let scene = tree.generate_clipped_scene(&InteractionContext::new(), 0.0);
    harness.compositor_mut().queue_positioned_text(scene.text);
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render");
    Frame::new(pixels, width, height)
}

#[cfg(feature = "text")]
fn count_pixels(
    frame: &Frame,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    pred: impl Fn([u8; 4]) -> bool,
) -> usize {
    let mut count = 0;
    for y in y0..y1.min(frame.height) {
        for x in x0..x1.min(frame.width) {
            if pred(frame.at(x, y)) {
                count += 1;
            }
        }
    }
    count
}

/// Phase 2 visual test: RTL/bidi text alignment (`TextAlign::Start`/`End`),
/// explicit RTL paragraph override on neutral/numeric text, and multi-line
/// wrapped RTL alignment verified via ink-edge pixel assertions.
#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend"]
fn rtl_bidi_text_and_alignment_edge_assertions() {
    use lumina::api::text_content::{TextAlign, TextOverflow, TextValign};

    const W: u32 = 420;
    const H: u32 = 280;

    let white = Color::WHITE;
    let scene = View::new()
        .direction(Direction::Rtl)
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .background(CANVAS)
                .column()
                .padding(Space::Px(12.0))
                .gap(Space::Px(10.0))
        })
        .children(vec![
            // Row 0 (y=12..62): RTL + TextAlign::Start -> Hebrew ink flush RIGHT
            View::new()
                .with_style(|s| {
                    s.width(396.0)
                        .height(50.0)
                        .background(CARD_BG)
                        .padding_inline(Space::Px(12.0))
                })
                .text("שלום עולם")
                .font_size(20.0)
                .text_color(white)
                .text_align(TextAlign::Start),
            // Row 1 (y=72..122): RTL + TextAlign::End -> Hebrew ink flush LEFT
            View::new()
                .with_style(|s| {
                    s.width(396.0)
                        .height(50.0)
                        .background(CARD_BG)
                        .padding_inline(Space::Px(12.0))
                })
                .text("שלום עולם")
                .font_size(20.0)
                .text_color(white)
                .text_align(TextAlign::End),
            // Row 2 (y=132..182): RTL + TextAlign::Start with Latin/numeric -> flush RIGHT
            View::new()
                .with_style(|s| {
                    s.width(396.0)
                        .height(50.0)
                        .background(CARD_BG)
                        .padding_inline(Space::Px(12.0))
                })
                .text("42 items!")
                .font_size(20.0)
                .text_color(white)
                .text_align(TextAlign::Start),
            // Row 3 (y=192..268): Multi-line RTL + TextAlign::Start -> BOTH lines flush RIGHT
            View::new()
                .with_style(|s| {
                    s.width(396.0)
                        .height(76.0)
                        .background(CARD_BG)
                        .padding(Space::Px(10.0))
                })
                .text("שלום עולם רחב\nקצר")
                .font_size(18.0)
                .line_height(26.0)
                .text_color(white)
                .text_align(TextAlign::Start)
                .text_valign(TextValign::Top)
                .text_overflow(TextOverflow::Wrap { max_lines: None }),
        ]);

    let frame = render_tree_with_text(W, H, scene);
    frame.capture("rtl/bidi_text_and_alignment");

    let is_bright_ink = |px: [u8; 4]| px[0] > 150 && px[1] > 150 && px[2] > 150;

    // Row 0: RTL Start -> bright ink on right half (x > 240), none on left half (x < 180)
    let r0_right = count_pixels(&frame, 240, 14, 400, 60, is_bright_ink);
    let r0_left = count_pixels(&frame, 20, 14, 180, 60, is_bright_ink);
    assert!(
        r0_right > 40 && r0_left == 0,
        "RTL Start Hebrew should sit on right edge: left={r0_left}, right={r0_right}"
    );

    // Row 1: RTL End -> bright ink on left half (x < 180), none on right half (x > 240)
    let r1_left = count_pixels(&frame, 20, 74, 180, 120, is_bright_ink);
    let r1_right = count_pixels(&frame, 240, 74, 400, 120, is_bright_ink);
    assert!(
        r1_left > 40 && r1_right == 0,
        "RTL End Hebrew should sit on left edge: left={r1_left}, right={r1_right}"
    );

    // Row 2: RTL Start "42 items!" -> bright ink on right half, none on left half
    let r2_right = count_pixels(&frame, 240, 134, 400, 180, is_bright_ink);
    let r2_left = count_pixels(&frame, 20, 134, 180, 180, is_bright_ink);
    assert!(
        r2_right > 40 && r2_left == 0,
        "RTL Start '42 items!' should sit on right edge: left={r2_left}, right={r2_right}"
    );

    // Row 3: Multi-line RTL Start -> second shorter line ("קצר", y=228..260) must also sit on right half
    let r3_line2_right = count_pixels(&frame, 280, 226, 402, 262, is_bright_ink);
    let r3_line2_left = count_pixels(&frame, 20, 226, 200, 262, is_bright_ink);
    assert!(
        r3_line2_right > 15 && r3_line2_left == 0,
        "RTL multi-line shorter second line should sit flush right: left={r3_line2_left}, right={r3_line2_right}"
    );
}

/// Phase 2 visual test: mixed LTR+RTL editable text with a cross-run selection
/// must render two visually disjoint highlight bands without painting over the
/// unselected Hebrew suffix between them, plus a visible caret.
#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend"]
fn rtl_mixed_bidi_disjoint_selection_and_caret() {
    use lumina::api::text_content::{CaretInfo, SelectionInfo, TextAlign, TextEditInfo};

    const W: u32 = 460;
    const H: u32 = 100;

    let text = "Hello שלום World";
    let sel_start = 3; // "lo "
    let sel_end = "Hello של".len(); // + "של" (leaving "ום" unselected in the visual middle)

    let edit_info = TextEditInfo {
        caret: Some(CaretInfo {
            byte_offset: sel_end,
            color: Color::rgb(255, 220, 40),
            width: 3.0,
            corner_radius: 0.0,
            height_padding: 2.0,
        }),
        selection: Some(SelectionInfo {
            anchor: sel_start,
            active: sel_end,
            color: Color::rgba(40, 140, 255, 160),
        }),
    };

    let scene = View::new()
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .background(CANVAS)
                .padding(Space::Px(20.0))
        })
        .text(text)
        .font_size(28.0)
        .line_height(36.0)
        .text_color(Color::WHITE)
        .text_align(TextAlign::Start)
        .text_edit_info(Some(edit_info));

    let frame = render_tree_with_text(W, H, scene);
    frame.capture("rtl/mixed_bidi_disjoint_selection");

    // Scan a horizontal row near the top of the selection band (above most glyph
    // ascenders, or counting columns with distinctly blue-tinted selection pixels)
    // to verify there are exactly 2 separate blue selection intervals.
    let is_selection_blue =
        |px: [u8; 4]| px[2] > 110 && px[2].saturating_sub(px[0]) > 40 && px[1] < 200;
    let mut blue_columns = vec![false; W as usize];
    for x in 0..W {
        let blue_in_col = count_pixels(&frame, x, 28, x + 1, 72, is_selection_blue);
        blue_columns[x as usize] = blue_in_col >= 8;
    }

    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut in_run: Option<usize> = None;
    for (x, &is_blue) in blue_columns.iter().enumerate() {
        match (in_run, is_blue) {
            (None, true) => in_run = Some(x),
            (Some(start), false) => {
                if x - start >= 4 {
                    runs.push((start, x));
                }
                in_run = None;
            }
            _ => {}
        }
    }
    if let Some(start) = in_run
        && W as usize - start >= 4
    {
        runs.push((start, W as usize));
    }

    assert_eq!(
        runs.len(),
        2,
        "mixed LTR+RTL selection must render 2 visually disjoint blue bands, got {runs:?}"
    );
    let gap = runs[1].0.saturating_sub(runs[0].1);
    assert!(
        gap >= 8,
        "unselected gap between disjoint bidi selection bands should be >= 8px, got {gap}px ({runs:?})"
    );

    // Verify bright yellow caret pixels are rendered.
    let yellow_caret = count_pixels(&frame, 0, 24, W, 76, |px| {
        px[0] > 210 && px[1] > 180 && px[2] < 100
    });
    assert!(
        yellow_caret >= 30,
        "expected visible yellow caret pixels, got {yellow_caret}"
    );
}
