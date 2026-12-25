//! Visual tests for CSS box-model borders and per-edge rounded borders.
//!
//! Covers:
//! - Per-edge borders following per-corner radii (open-bottom folder tabs,
//!   single-edge borders with elliptical inner corners, asymmetric widths).
//! - Multi-color per-edge borders with antialiased CSS corner miters (both
//!   rounded boxes and full-width CSS border triangles).
//! - CSS box-model layout reservation: children stay inside borders, negative
//!   margins overlap a parent's border (raised tab opening into its pane), and
//!   `overflow: hidden` clips children to the padding box inside the border.
//! - HiDPI 2× scaling of per-edge rounded borders.

use crate::common::frame::{Frame, linear_rgb};
use lumina::Radius;
use lumina::api::{AlignItems, Color, Overflow, Style, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

fn render_view(harness: &mut CompositorTestHarness, root: View) -> Frame {
    let (width, height) = harness.dimensions();
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);
    let px = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render");
    Frame::new(px, width, height)
}

fn render_view_hidpi(width: u32, height: u32, scale: f32, root: View) -> Frame {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    let pw = (width as f32 * scale) as u32;
    let ph = (height as f32 * scale) as u32;
    let mut ctx =
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(pw, ph))).expect("context");
    ctx.compositor_mut().set_scale_factor(scale);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.set_scale_factor(scale);
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    let px = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render");
    Frame::new(px, pw, ph)
}

fn assert_pixel_near(frame: &Frame, x: u32, y: u32, expected: Color, tol: u8, label: &str) {
    let got = frame.at(x, y);
    let exp_lin = linear_rgb(expected);
    let exp = [
        crate::common::frame::srgb_byte(exp_lin[0]),
        crate::common::frame::srgb_byte(exp_lin[1]),
        crate::common::frame::srgb_byte(exp_lin[2]),
    ];
    for c in 0..3 {
        let diff = got[c].abs_diff(exp[c]);
        assert!(
            diff <= tol,
            "{label} at ({x}, {y}) channel {c}: got {:?}, expected {:?} (tol {tol})",
            &got[..3],
            exp
        );
    }
}

/// Per-edge borders must follow the box's corner radii rather than painting
/// flat rectangles that protrude past rounded corners.
#[test]
#[ignore = "requires GPU backend"]
fn per_edge_borders_follow_corner_radii() {
    const W: u32 = 340;
    const H: u32 = 140;
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    let fill = Color::rgb(240, 240, 245);
    let border = Color::rgb(40, 110, 220);
    let accent = Color::rgb(220, 60, 60);

    // 1. Open-bottom folder tab: 2px top/left/right border, 12px top radii.
    let folder_tab = View::new().style(
        Style::new()
            .absolute()
            .left(20.0)
            .top(20.0)
            .width(90.0)
            .height(90.0)
            .background(fill)
            .corner_radii([
                Radius::Px(12.0),
                Radius::Px(12.0),
                Radius::None,
                Radius::None,
            ])
            .border_top(2.0, border)
            .border_left(2.0, border)
            .border_right(2.0, border),
    );

    // 2. Single bottom edge on a fully rounded pill-like box: elliptical inner corner.
    let bottom_only = View::new().style(
        Style::new()
            .absolute()
            .left(130.0)
            .top(20.0)
            .width(90.0)
            .height(90.0)
            .background(fill)
            .corner_radius(Radius::Px(16.0))
            .border_bottom(4.0, border),
    );

    // 3. Thick left accent + thin other edges on a rounded card.
    let accent_card = View::new().style(
        Style::new()
            .absolute()
            .left(240.0)
            .top(20.0)
            .width(80.0)
            .height(90.0)
            .background(fill)
            .corner_radius(Radius::Px(12.0))
            .border_left(6.0, accent)
            .border_top(1.0, border)
            .border_right(1.0, border)
            .border_bottom(1.0, border),
    );

    let root = View::new()
        .style(Style::new().width(W as f32).height(H as f32))
        .child(folder_tab)
        .child(bottom_only)
        .child(accent_card);

    let frame = render_view(&mut harness, root);
    frame.capture("css_borders/per_edge_rounded");

    // 1. Folder tab: outside the rounded top-left corner must be pure black
    //    (old flat-rect per-edge borders painted square border pixels here!).
    assert_pixel_near(
        &frame,
        21,
        21,
        Color::BLACK,
        2,
        "outside folder tab top-left arc",
    );
    assert_pixel_near(
        &frame,
        108,
        21,
        Color::BLACK,
        2,
        "outside folder tab top-right arc",
    );
    // Top, left, right straight edges show border colour.
    assert_pixel_near(&frame, 65, 20, border, 3, "folder tab top border");
    assert_pixel_near(&frame, 20, 65, border, 3, "folder tab left border");
    assert_pixel_near(&frame, 109, 65, border, 3, "folder tab right border");
    // Open bottom edge has pure fill right down to the last row (y = 109).
    assert_pixel_near(&frame, 65, 109, fill, 3, "folder tab open bottom fill");

    // 2. Bottom-only rounded box: outside bottom-left rounded corner is black,
    //    bottom straight edge is border, top edge is fill.
    assert_pixel_near(
        &frame,
        132,
        107,
        Color::BLACK,
        2,
        "outside bottom-only bottom-left arc",
    );
    assert_pixel_near(&frame, 175, 108, border, 3, "bottom-only bottom border");
    assert_pixel_near(&frame, 175, 21, fill, 3, "bottom-only top fill (no border)");

    // 3. Asymmetric accent card: left edge is 6px accent, interior is fill,
    //    right edge is 1px blue.
    assert_pixel_near(&frame, 242, 65, accent, 3, "accent card left border");
    assert_pixel_near(&frame, 250, 65, fill, 3, "accent card interior fill");
    assert_pixel_near(&frame, 319, 65, border, 3, "accent card right border");
}

/// Different border colours on adjacent edges join cleanly along the CSS
/// miter diagonal, both on rounded boxes and on full-width CSS border triangles.
#[test]
#[ignore = "requires GPU backend"]
fn per_edge_borders_miter_different_colors() {
    const W: u32 = 280;
    const H: u32 = 120;
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    let red = Color::rgb(220, 40, 40);
    let green = Color::rgb(40, 190, 60);
    let blue = Color::rgb(40, 90, 230);
    let yellow = Color::rgb(235, 200, 30);
    let fill = Color::rgb(30, 30, 36);

    // 1. Unequal widths + 4 distinct colours + rounded corners.
    let rounded_miter = View::new().style(
        Style::new()
            .absolute()
            .left(20.0)
            .top(20.0)
            .width(100.0)
            .height(80.0)
            .background(fill)
            .corner_radius(Radius::Px(14.0))
            .border_top(10.0, red)
            .border_right(6.0, green)
            .border_bottom(10.0, blue)
            .border_left(6.0, yellow),
    );

    // 2. Classic CSS border triangle: borders consume the whole 60x60 box.
    let triangle_box = View::new().style(
        Style::new()
            .absolute()
            .left(160.0)
            .top(30.0)
            .width(60.0)
            .height(60.0)
            .border_top(30.0, red)
            .border_right(30.0, green)
            .border_bottom(30.0, blue)
            .border_left(30.0, yellow),
    );

    let root = View::new()
        .style(Style::new().width(W as f32).height(H as f32))
        .child(rounded_miter)
        .child(triangle_box);

    let frame = render_view(&mut harness, root);
    frame.capture("css_borders/per_edge_miters");

    // Rounded miter: each side holds its own colour; interior holds fill.
    assert_pixel_near(&frame, 70, 24, red, 3, "rounded miter top");
    assert_pixel_near(&frame, 117, 60, green, 3, "rounded miter right");
    assert_pixel_near(&frame, 70, 95, blue, 3, "rounded miter bottom");
    assert_pixel_near(&frame, 22, 60, yellow, 3, "rounded miter left");
    assert_pixel_near(&frame, 70, 60, fill, 3, "rounded miter interior");

    // Full-width CSS border triangles: four triangular quadrants meet at (190, 60).
    assert_pixel_near(&frame, 190, 40, red, 3, "triangle top quadrant");
    assert_pixel_near(&frame, 210, 60, green, 3, "triangle right quadrant");
    assert_pixel_near(&frame, 190, 80, blue, 3, "triangle bottom quadrant");
    assert_pixel_near(&frame, 170, 60, yellow, 3, "triangle left quadrant");
}

/// Borders reserve layout space so children sit inside them, negative margins
/// let a raised tab cover its bar's bottom border, and `overflow: hidden`
/// clips children strictly inside the border's inner edge.
#[test]
#[ignore = "requires GPU backend"]
fn borders_reserve_layout_space_and_clip_children() {
    const W: u32 = 340;
    const H: u32 = 130;
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    let red = Color::rgb(220, 50, 50);
    let green = Color::rgb(50, 190, 80);
    let blue = Color::rgb(50, 110, 230);
    let tab_fill = Color::rgb(240, 240, 240);
    let page = Color::rgb(210, 215, 222);

    // 1. Auto-sized bordered box with a child: border is visible all around.
    let auto_box = View::new()
        .style(
            Style::new()
                .absolute()
                .left(16.0)
                .top(20.0)
                .border(4.0, red)
                .background(page),
        )
        .child(View::new().style(Style::new().width(50.0).height(50.0).background(green)));

    // 2. Classic CSS / Vista raised tab opening into its pane:
    //    bar has 2px red bottom border; active tab has margin_bottom(-2) +
    //    open-bottom 2px border and covers the red rule with its fill.
    let active_tab = View::new().style(
        Style::new()
            .width(50.0)
            .height(34.0)
            .margin_bottom(-2.0)
            .background(tab_fill)
            .corner_radii([Radius::Px(6.0), Radius::Px(6.0), Radius::None, Radius::None])
            .border_top(2.0, red)
            .border_left(2.0, red)
            .border_right(2.0, red),
    );
    let inactive_tab = View::new().style(Style::new().width(50.0).height(32.0));
    let tab_bar = View::new()
        .style(
            Style::new()
                .absolute()
                .left(96.0)
                .top(28.0)
                .row()
                .gap(lumina::Space::Px(4.0))
                .align(AlignItems::Stretch)
                .border_bottom(2.0, red),
        )
        .child(active_tab)
        .child(inactive_tab);

    // 3. Rounded `overflow: hidden` container with 3px red border and an
    //    oversized blue child: border must survive intact around the child.
    let clipped_card = View::new()
        .style(
            Style::new()
                .absolute()
                .left(230.0)
                .top(20.0)
                .width(80.0)
                .height(70.0)
                .corner_radius(Radius::Px(12.0))
                .border(3.0, red)
                .overflow(Overflow::Hidden)
                .background(page),
        )
        .child(View::new().style(Style::new().width(140.0).height(140.0).background(blue)));

    let root = View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .background(page),
        )
        .child(auto_box)
        .child(tab_bar)
        .child(clipped_card);

    let frame = render_view(&mut harness, root);
    frame.capture("css_borders/box_model_and_clip");

    // 1. Auto-sized box: 58x58 outer at (16, 20); 4px red border, 50x50 green child at (20, 24).
    assert_pixel_near(&frame, 45, 21, red, 3, "auto box top border");
    assert_pixel_near(&frame, 17, 49, red, 3, "auto box left border");
    assert_pixel_near(&frame, 45, 76, red, 3, "auto box bottom border");
    assert_pixel_near(&frame, 45, 49, green, 3, "auto box child fill");

    // 2. Raised tab bar at (96, 28), height 34 (32 content + 2 bottom border):
    //    bottom rule sits on y = 60..62.
    //    Under active tab (x = 96..146): tab_fill covers the red rule!
    assert_pixel_near(
        &frame,
        121,
        61,
        tab_fill,
        3,
        "active raised tab opens through the bar's bottom border",
    );
    //    Under inactive tab (x = 150..200): the bar's red rule is visible!
    assert_pixel_near(
        &frame,
        175,
        61,
        red,
        3,
        "bar's bottom border stays visible under inactive tab",
    );

    // 3. Clipped card at (230, 20), 80x70, 3px red border:
    //    border survives on all 4 sides while blue child fills the inside.
    assert_pixel_near(&frame, 270, 21, red, 3, "clipped card top border");
    assert_pixel_near(&frame, 231, 55, red, 3, "clipped card left border");
    assert_pixel_near(&frame, 308, 55, red, 3, "clipped card right border");
    assert_pixel_near(&frame, 270, 88, red, 3, "clipped card bottom border");
    assert_pixel_near(&frame, 270, 55, blue, 3, "clipped card interior child");
}

/// HiDPI 2× rendering of per-edge rounded borders keeps crisp device-pixel
/// strokes and clean rounded corners.
#[test]
#[ignore = "requires GPU backend"]
fn per_edge_borders_hidpi_2x() {
    let fill = Color::rgb(240, 240, 245);
    let border = Color::rgb(40, 110, 220);

    let tab = View::new().style(
        Style::new()
            .absolute()
            .left(20.0)
            .top(20.0)
            .width(80.0)
            .height(50.0)
            .background(fill)
            .corner_radii([Radius::Px(8.0), Radius::Px(8.0), Radius::None, Radius::None])
            .border_top(1.0, border)
            .border_left(1.0, border)
            .border_right(1.0, border),
    );
    let root = View::new()
        .style(Style::new().width(120.0).height(90.0))
        .child(tab);

    let frame = render_view_hidpi(120, 90, 2.0, root);
    frame.capture("css_borders/per_edge_hidpi_2x");

    // In 2x device px, box is [40..200) x [40..140) with 2px top/left/right border.
    assert_pixel_near(&frame, 41, 41, Color::BLACK, 2, "2x outside top-left arc");
    assert_pixel_near(&frame, 120, 40, border, 3, "2x top border row 0");
    assert_pixel_near(&frame, 120, 41, border, 3, "2x top border row 1");
    assert_pixel_near(&frame, 120, 43, fill, 3, "2x interior below top border");
    assert_pixel_near(&frame, 120, 139, fill, 3, "2x open bottom fill");
}

/// Top+bottom divider, left+bottom L-shape, and varying bottom border widths
/// (1, 2, 3, 5px) render cleanly without leaking onto unset edges.
#[test]
#[ignore = "requires GPU backend"]
fn per_edge_top_bottom_l_shape_and_varying_widths() {
    const W: u32 = 340;
    const H: u32 = 160;
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    let bg = Color::rgb(245, 246, 250);
    let fill = Color::rgb(255, 255, 255);
    let accent = Color::rgb(64, 122, 217);
    let rule = Color::rgb(180, 184, 192);

    // 1. Top + bottom divider at (16, 16), 90x50, 2px top & bottom rule, open left/right.
    let top_bottom = View::new().style(
        Style::new()
            .absolute()
            .left(16.0)
            .top(16.0)
            .width(90.0)
            .height(50.0)
            .background(fill)
            .border_top(2.0, rule)
            .border_bottom(2.0, rule),
    );

    // 2. L-shaped (left 4px accent + bottom 2px rule) at (126, 16), 90x50, open top/right.
    let l_shape = View::new().style(
        Style::new()
            .absolute()
            .left(126.0)
            .top(16.0)
            .width(90.0)
            .height(50.0)
            .background(fill)
            .border_left(4.0, accent)
            .border_bottom(2.0, rule),
    );

    // 3. Varying bottom border widths: 1, 2, 3, 5px in Row 2 (y = 84, height = 50).
    let mut root = View::new()
        .style(Style::new().width(W as f32).height(H as f32).background(bg))
        .child(top_bottom)
        .child(l_shape);

    let widths = [1.0f32, 2.0, 3.0, 5.0];
    for (i, &bw) in widths.iter().enumerate() {
        let x = 16.0 + i as f32 * 80.0;
        root = root.child(
            View::new().style(
                Style::new()
                    .absolute()
                    .left(x)
                    .top(84.0)
                    .width(64.0)
                    .height(50.0)
                    .background(fill)
                    .border_bottom(bw, accent),
            ),
        );
    }

    let frame = render_view(&mut harness, root);
    frame.capture("css_borders/per_edge_l_shape_and_widths");

    // Top + bottom: top at y=16..18, bottom at y=64..66, left/right stay fill.
    assert_pixel_near(&frame, 61, 16, rule, 3, "top+bottom top edge");
    assert_pixel_near(&frame, 61, 64, rule, 3, "top+bottom bottom edge");
    assert_pixel_near(&frame, 17, 41, fill, 3, "top+bottom open left edge");
    assert_pixel_near(&frame, 104, 41, fill, 3, "top+bottom open right edge");

    // L-shape: top stays fill, left 4px is accent, bottom 2px at center is rule, right stays fill.
    assert_pixel_near(&frame, 171, 17, fill, 3, "L-shape open top edge");
    assert_pixel_near(&frame, 128, 41, accent, 3, "L-shape left accent border");
    assert_pixel_near(
        &frame,
        131,
        41,
        fill,
        3,
        "L-shape interior past 4px left border",
    );
    assert_pixel_near(&frame, 171, 64, rule, 3, "L-shape bottom border");
    assert_pixel_near(&frame, 214, 41, fill, 3, "L-shape open right edge");

    // Varying bottom border widths at y = 84 + 50 = 134 bottom edge:
    for (i, &bw) in widths.iter().enumerate() {
        let cx = 16 + i as u32 * 80 + 32;
        let stroke_y = 134 - bw as u32;
        let above_y = stroke_y - 2;
        assert_pixel_near(
            &frame,
            cx,
            above_y,
            fill,
            3,
            "interior above varying bottom border",
        );
        assert_pixel_near(&frame, cx, 133, accent, 3, "bottom border last pixel");
        assert_pixel_near(&frame, cx, stroke_y, accent, 3, "bottom border top pixel");
        assert_pixel_near(
            &frame,
            cx,
            85,
            fill,
            3,
            "varying bottom border open top edge",
        );
    }
}
