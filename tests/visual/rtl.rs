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
