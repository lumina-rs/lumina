//! A view outside its ancestor's clip still draws what it paints inside it.
//!
//! The walk skips a child whose painting cannot reach the visible area. What
//! a view paints is more than its layout box: shadows, filters and outlines
//! spread past it, its text can overflow it, its transforms move it, and its
//! descendants can sit anywhere. Each scene here lays a view out wholly
//! outside a clipping root and has it paint on screen.

use lumina::api::{Color, Filter, Position, Style, View};
use lumina::layout::ViewTree;
use lumina::{HeadlessConfig, HeadlessContext, NodeTransform, Overflow};

const CLEAR: wgpu::Color = wgpu::Color::BLACK;
const SIZE: (u32, u32) = (240, 140);
/// Levels a sampled channel may differ from the colour the view paints.
const TOLERANCE: u8 = 3;
const GREEN: [u8; 3] = [26, 200, 60];

fn srgb([r, g, b]: [u8; 3]) -> Color {
    Color::srgb(
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
    )
}

/// An absolutely placed `width`×`height` box at `(left, top)`.
fn placed((left, top): (f32, f32), (width, height): (f32, f32)) -> Style {
    Style::new()
        .position(Position::Absolute)
        .left(left)
        .top(top)
        .width(width)
        .height(height)
}

/// Renders `child` under a root the size of the window, which clips when
/// `clipped`; `prepare` adjusts the laid-out tree first.
fn render_with(child: View, clipped: bool, prepare: impl FnOnce(&mut ViewTree)) -> Vec<u8> {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(SIZE.0, SIZE.1).with_text(),
    ))
    .expect("context");
    let root_style = Style::new().width(SIZE.0 as f32).height(SIZE.1 as f32);
    let root_style = if clipped {
        root_style.overflow(Overflow::Hidden)
    } else {
        root_style
    };
    let mut tree = ViewTree::new(View::new().style(root_style).child(child)).expect("tree");
    match ctx.compositor_mut().text_renderer_mut() {
        Some(measurer) => tree.compute_layout_with_text(SIZE.0 as f32, SIZE.1 as f32, measurer),
        None => tree.compute_layout(SIZE.0 as f32, SIZE.1 as f32),
    }
    .expect("layout");
    prepare(&mut tree);
    ctx.render_clipped_view_tree(&tree, CLEAR).expect("render")
}

/// Renders `child` under a clipping root the size of the window.
fn render(child: View) -> Vec<u8> {
    render_with(child, true, |_| {})
}

/// Asserts every pixel of the `[x0, x1) × [y0, y1)` block reads `rgb`, naming
/// how many do not and the first few.
fn assert_block(pixels: &[u8], (x0, x1): (u32, u32), (y0, y1): (u32, u32), rgb: [u8; 3]) {
    let wrong: Vec<((u32, u32), [u8; 3])> = (x0..x1)
        .flat_map(|x| (y0..y1).map(move |y| (x, y)))
        .filter_map(|(x, y)| {
            let i = ((y * SIZE.0 + x) * 4) as usize;
            let got = [pixels[i], pixels[i + 1], pixels[i + 2]];
            let off = got.iter().zip(rgb).any(|(g, w)| g.abs_diff(w) > TOLERANCE);
            off.then_some(((x, y), got))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} pixels are not {rgb:?}; the first: {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(4)]
    );
}

/// The box spans x −60 to −20; its shadow, 120 px right, x 60 to 100.
#[test]
#[ignore = "requires GPU backend"]
fn a_drop_shadow_filter_cast_on_screen_draws() {
    let pixels = render(
        View::new().style(
            placed((-60.0, 40.0), (40.0, 40.0))
                .background(Color::WHITE)
                .filter(Filter::DropShadow {
                    offset: [120.0, 0.0],
                    blur: 0.0,
                    color: srgb(GREEN),
                }),
        ),
    );
    assert_block(&pixels, (64, 96), (44, 76), GREEN);
}

#[test]
#[ignore = "requires GPU backend"]
fn a_box_shadow_cast_on_screen_draws() {
    let pixels = render(
        View::new().style(
            placed((-60.0, 40.0), (40.0, 40.0))
                .background(Color::WHITE)
                .shadow(0.0, srgb(GREEN), [120.0, 0.0]),
        ),
    );
    assert_block(&pixels, (64, 96), (44, 76), GREEN);
}

/// The box ends at x −4; a 10 px outline 14 px out covers x 10 to 20.
#[test]
#[ignore = "requires GPU backend"]
fn an_outline_reaching_on_screen_draws() {
    let pixels = render(
        View::new().style(
            placed((-44.0, 40.0), (40.0, 40.0))
                .background(Color::WHITE)
                .outline(10.0, srgb(GREEN))
                .outline_offset(14.0),
        ),
    );
    assert_block(&pixels, (12, 18), (50, 70), GREEN);
}

/// The parent spans x −100 to −60; its child is placed 140 px into it.
#[test]
#[ignore = "requires GPU backend"]
fn a_child_placed_on_screen_from_an_off_screen_parent_draws() {
    let pixels = render(
        View::new()
            .style(placed((-100.0, 40.0), (40.0, 40.0)))
            .child(View::new().style(placed((140.0, 0.0), (40.0, 40.0)).background(srgb(GREEN)))),
    );
    assert_block(&pixels, (44, 76), (44, 76), GREEN);
}

#[test]
#[ignore = "requires GPU backend"]
fn a_view_translated_on_screen_draws() {
    let pixels = render(
        View::new().style(
            placed((-100.0, 40.0), (40.0, 40.0))
                .background(srgb(GREEN))
                .translation(140.0, 0.0),
        ),
    );
    assert_block(&pixels, (44, 76), (44, 76), GREEN);
}

/// The view is laid out left of the window; the transform a FLIP move or an
/// exit animation writes paints it 140 px to the right, on screen.
#[test]
#[ignore = "requires GPU backend"]
fn a_view_moved_on_screen_by_its_node_transform_draws() {
    let view = View::new()
        .key("moving")
        .style(placed((-100.0, 40.0), (40.0, 40.0)).background(srgb(GREEN)));
    let pixels = render_with(view, true, |tree| {
        let moved = NodeTransform {
            offset: (140.0, 0.0),
            ..NodeTransform::default()
        };
        assert!(tree.set_node_transform_by_key("moving", moved));
    });
    assert_block(&pixels, (44, 76), (44, 76), GREEN);
}

/// The box is 20 px tall and sits 60 px above the window, but the run
/// wrapped in it is many lines taller. The lines past the box's bottom land
/// on screen, exactly as they do with nothing to cull against.
#[test]
#[ignore = "requires GPU backend"]
fn wrapped_text_overflowing_its_box_onto_screen_draws() {
    let label = || {
        View::new()
            .style(placed((20.0, -60.0), (100.0, 20.0)))
            .text("WWWW ".repeat(40))
            .font_size(16.0)
            .text_color(Color::WHITE)
    };
    let culled = render_with(label(), true, |_| {});
    let unculled = render_with(label(), false, |_| {});

    let lit = |pixels: &[u8]| {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 128)
            .count()
    };
    assert!(lit(&unculled) > 0, "the run reaches the window");
    assert_eq!(lit(&culled), lit(&unculled));
    assert!(culled == unculled, "culling changed what the window shows");
}
