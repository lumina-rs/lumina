//! Every filter layer in a frame draws, however many there are and however
//! large.
//!
//! A filtered view renders into a layer of its own: scratch targets for its
//! subtree and chain, uniforms for its passes. None of that may bound how
//! many layers a frame holds. Each scene here asks for more layers than some
//! fixed budget would allow — on the first frame, when nothing is cached, and
//! on every frame, when the chain changes and nothing can be — and samples
//! every layer. The last asks for one layer larger than any texture.

use lumina::api::{Color, Filter, Position, Style, View};
use lumina::layout::ViewTree;
use lumina::{HeadlessConfig, HeadlessContext, Overflow};

const CLEAR: wgpu::Color = wgpu::Color::BLACK;
/// Levels a sampled channel may differ from the colour the view paints.
const TOLERANCE: u8 = 3;

/// A pixel, and the sRGB colour a layer should have drawn there.
type Sample = ((u32, u32), [u8; 3]);

/// A box at `(left, top)` painted the sRGB colour `rgb` and blurred by
/// `sigma`, with `label` on it when given.
fn blurred_box(
    (left, top): (f32, f32),
    (width, height): (f32, f32),
    [r, g, b]: [u8; 3],
    sigma: f32,
    label: Option<String>,
) -> View {
    let view = View::new().style(
        Style::new()
            .position(Position::Absolute)
            .left(left)
            .top(top)
            .width(width)
            .height(height)
            .background(Color::srgb(
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
            ))
            .filter(Filter::Blur(sigma)),
    );
    match label {
        Some(label) => view.child(
            View::new()
                .text(label)
                .font_size(10.0)
                .text_color(Color::WHITE),
        ),
        None => view,
    }
}

/// A distinct sRGB colour per index below 100, so no two layers share a
/// cached render.
fn color_of(i: usize) -> [u8; 3] {
    let i = i as u8;
    [60 + i, 220 - i, 100]
}

/// `children` under a clipping root, laid out in a `width`×`height` window.
fn laid_out(
    ctx: &mut HeadlessContext,
    (width, height): (u32, u32),
    children: Vec<View>,
) -> ViewTree {
    let root = View::new()
        .style(
            Style::new()
                .width(width as f32)
                .height(height as f32)
                .overflow(Overflow::Hidden),
        )
        .children(children);
    let mut tree = ViewTree::new(root).expect("tree");
    match ctx.compositor_mut().text_renderer_mut() {
        Some(measurer) => tree.compute_layout_with_text(width as f32, height as f32, measurer),
        None => tree.compute_layout(width as f32, height as f32),
    }
    .expect("layout");
    tree
}

/// The indices of the `(x, y)` samples whose pixel is not the sRGB colour
/// beside it.
fn undrawn(pixels: &[u8], width: u32, samples: impl Iterator<Item = Sample>) -> Vec<usize> {
    samples
        .enumerate()
        .filter(|(_, ((x, y), rgb))| {
            let i = ((y * width + x) * 4) as usize;
            pixels[i..i + 3]
                .iter()
                .zip(rgb)
                .any(|(got, want)| got.abs_diff(*want) > TOLERANCE)
        })
        .map(|(index, _)| index)
        .collect()
}

/// Eight blurred boxes in a row, `sigma` each; their centres and colours.
fn row_of_eight(sigma: f32) -> (Vec<View>, Vec<Sample>) {
    (0..8)
        .map(|i| {
            let left = 10.0 + i as f32 * 100.0;
            let color = color_of(i * 12);
            (
                blurred_box((left, 30.0), (50.0, 40.0), color, sigma, None),
                ((left as u32 + 25, 50), color),
            )
        })
        .unzip()
}

#[test]
#[ignore = "requires GPU backend"]
fn eight_filter_layers_all_draw_on_the_first_frame() {
    let size = (900, 120);
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(size.0, size.1)))
        .expect("context");
    let (boxes, samples) = row_of_eight(2.0);
    let tree = laid_out(&mut ctx, size, boxes);

    let pixels = ctx.render_clipped_view_tree(&tree, CLEAR).expect("render");
    let missing = undrawn(&pixels, size.0, samples.into_iter());
    assert!(missing.is_empty(), "layers {missing:?} did not draw");
}

/// Eight copies of one blurred box, each placed by its own inset: the first
/// renders the layer, the other seven composite that render.
#[test]
#[ignore = "requires GPU backend"]
fn copies_of_one_layer_share_its_render() {
    const RED: [u8; 3] = [230, 26, 26];
    let size = (900, 120);
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(size.0, size.1)))
        .expect("context");
    let (boxes, samples): (Vec<View>, Vec<Sample>) = (0..8)
        .map(|i| {
            let left = 10.0 + i as f32 * 100.0;
            (
                blurred_box((left, 30.0), (50.0, 40.0), RED, 2.0, None),
                ((left as u32 + 25, 50), RED),
            )
        })
        .unzip();
    let tree = laid_out(&mut ctx, size, boxes);

    let pixels = ctx.render_clipped_view_tree(&tree, CLEAR).expect("render");
    assert_eq!(
        ctx.compositor_mut().take_layer_filter_cache_stats(),
        (7, 1),
        "(hits, misses) on the first frame"
    );
    let missing = undrawn(&pixels, size.0, samples.into_iter());
    assert!(missing.is_empty(), "copies {missing:?} did not draw");
}

/// The never-draws case: a chain that changes every frame misses the layer
/// cache every frame, so every layer renders every frame.
#[test]
#[ignore = "requires GPU backend"]
fn layers_whose_chain_changes_every_frame_all_draw_every_frame() {
    let size = (900, 120);
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(size.0, size.1)))
        .expect("context");
    for frame in 0..3 {
        let (boxes, samples) = row_of_eight(1.0 + frame as f32 * 0.5);
        let tree = laid_out(&mut ctx, size, boxes);
        let pixels = ctx.render_clipped_view_tree(&tree, CLEAR).expect("render");
        let (_, misses) = ctx.compositor_mut().take_layer_filter_cache_stats();
        assert_eq!(misses, 8, "frame {frame} must render every layer afresh");
        let missing = undrawn(&pixels, size.0, samples.into_iter());
        assert!(
            missing.is_empty(),
            "frame {frame}: layers {missing:?} did not draw"
        );
    }
}

/// More labelled layers than a frame has uniform slots: each layer's quad
/// pass and text pass bind uniforms of their own, so none may come from a
/// budget shared with the rest of the frame.
#[test]
#[ignore = "requires GPU backend"]
fn more_labelled_layers_than_uniform_slots_all_draw() {
    const COLUMNS: usize = 10;
    const ROWS: usize = 8;
    let size = (900, 300);
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(size.0, size.1).with_text(),
    ))
    .expect("context");
    let (boxes, samples): (Vec<View>, Vec<_>) = (0..COLUMNS * ROWS)
        .map(|i| {
            let left = 5.0 + (i % COLUMNS) as f32 * 90.0;
            let top = 5.0 + (i / COLUMNS) as f32 * 36.0;
            let color = color_of(i);
            (
                blurred_box((left, top), (60.0, 30.0), color, 1.0, Some(i.to_string())),
                // Clear of the label in the top-left corner.
                ((left as u32 + 45, top as u32 + 22), color),
            )
        })
        .unzip();
    let tree = laid_out(&mut ctx, size, boxes);

    let pixels = ctx.render_clipped_view_tree(&tree, CLEAR).expect("render");
    let missing = undrawn(&pixels, size.0, samples.into_iter());
    assert!(missing.is_empty(), "layers {missing:?} did not draw");
}

/// A blurred view taller than any device's largest texture, under a
/// window-sized clip: its layer is cut to what shows, and the view draws
/// blurred.
#[test]
#[ignore = "requires GPU backend"]
fn a_blurred_view_taller_than_any_texture_draws_blurred() {
    // Past the 32768 of the largest `max_texture_dimension_2d` a GPU reports.
    const TALLER_THAN_ANY_TEXTURE: f32 = 40_000.0;
    const RED: [u8; 3] = [230, 26, 26];
    let size = (400, 300);
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(size.0, size.1)))
        .expect("context");
    let page = blurred_box(
        (20.0, -500.0),
        (300.0, TALLER_THAN_ANY_TEXTURE),
        RED,
        4.0,
        None,
    );
    let tree = laid_out(&mut ctx, size, vec![page]);

    let pixels = ctx.render_clipped_view_tree(&tree, CLEAR).expect("render");
    assert!(
        undrawn(&pixels, size.0, [((170, 150), RED)].into_iter()).is_empty(),
        "the page's middle is its colour"
    );
    // The left edge, blurred: half the colour over black.
    let edge = pixels[((150 * size.0 + 20) * 4) as usize];
    assert!(
        (60..200).contains(&edge),
        "the page's edge is soft, not cut or missing: red {edge}"
    );
}
