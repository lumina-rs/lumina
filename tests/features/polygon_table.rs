//! The polygon table holds what a render call draws and the polygons an app
//! pinned, however long the compositor runs.
//!
//! Polygon, line and arc quads read their geometry from a table row. A shape
//! drawn every frame keeps one row; a shape that changes every frame (an
//! animated arc) frees the last frame's row for this frame's; an instance
//! converted once keeps its row for as long as frames draw it; and a pinned
//! row keeps its ID through frames that do not.

use lumina::api::{Quad, Style, View};
use lumina::layout::ViewTree;
use lumina::{Color, HeadlessConfig, HeadlessContext, Shape};

const W: u32 = 200;
const H: u32 = 100;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;

fn context() -> HeadlessContext {
    pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H))).expect("headless context")
}

fn live_rows(ctx: &mut HeadlessContext) -> usize {
    ctx.compositor_mut()
        .polygons_mut()
        .expect("polygon table")
        .len()
}

/// A laid-out tree holding `shape` as a white 80 px box.
fn tree_with(shape: Shape) -> ViewTree {
    let root = View::new()
        .style(Style::new().width(W as f32).height(H as f32))
        .child(
            View::new().style(
                Style::new()
                    .width(80.0)
                    .height(80.0)
                    .shape(shape)
                    .background(Color::WHITE),
            ),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    tree
}

/// A white 80 px `shape` at `x`.
fn quad(shape: Shape, x: f32) -> Quad {
    Quad::new()
        .at(x, 10.0)
        .size(80.0, 80.0)
        .with_style(Style::new().shape(shape).background(Color::WHITE))
}

/// The left half of a frame, where the hexagon draws; arcs draw in the right.
fn left_half(pixels: &[u8]) -> Vec<u8> {
    let row_bytes = W as usize * 4;
    pixels
        .chunks_exact(row_bytes)
        .flat_map(|row| row[..row_bytes / 2].iter().copied())
        .collect()
}

fn left_half_of_frame(ctx: &HeadlessContext) -> Vec<u8> {
    left_half(&ctx.read_pixels().expect("pixels"))
}

#[test]
#[ignore = "requires GPU backend"]
fn a_polygon_drawn_every_frame_keeps_one_row_on_both_paths() {
    let mut ctx = context();
    let tree = tree_with(Shape::hexagon());
    for frame in 1..=10 {
        ctx.render_view_tree(&tree, CLEAR).expect("flat frame");
        assert_eq!(
            live_rows(&mut ctx),
            2,
            "flat frame {frame}: the default and the hexagon"
        );
        ctx.render_view_tree(&tree, CLEAR).expect("clipped frame");
        assert_eq!(live_rows(&mut ctx), 2, "clipped frame {frame}");
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn an_animated_arc_keeps_the_table_at_one_frames_rows() {
    let mut ctx = context();
    for frame in 1..=200 {
        let tree = tree_with(Shape::progress_ring(frame as f32 / 200.0));
        ctx.render_view_tree(&tree, CLEAR).expect("frame");
        assert_eq!(
            live_rows(&mut ctx),
            2,
            "frame {frame}: the default and this frame's arc"
        );
    }
}

/// Each frame converts a new arc, which takes the lowest free row: the
/// hexagon's, had a frame let it go.
#[test]
#[ignore = "requires GPU backend"]
fn an_instance_converted_once_keeps_its_shape_while_frames_draw_it() {
    let mut ctx = context();
    let hexagon = quad(Shape::hexagon(), 10.0).to_instance(ctx.compositor_mut());
    ctx.render(&[hexagon], CLEAR).expect("first frame");
    let first = left_half_of_frame(&ctx);

    for frame in 1..=20 {
        let arc = quad(Shape::progress_ring(frame as f32 / 20.0), 110.0)
            .to_instance(ctx.compositor_mut());
        ctx.render(&[hexagon, arc], CLEAR).expect("frame");
        assert!(
            left_half_of_frame(&ctx) == first,
            "frame {frame} drew the hexagon differently"
        );
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn a_pinned_polygon_keeps_its_id_through_frames_that_do_not_draw_it() {
    let mut ctx = context();
    let pinned = ctx
        .compositor_mut()
        .polygons_mut()
        .expect("polygon table")
        .add_shape(&Shape::hexagon());
    let hexagon = quad(Shape::hexagon(), 10.0).to_instance(ctx.compositor_mut());
    assert_eq!(
        hexagon.polygon_id, pinned,
        "a quad of a pinned shape resolves to its row"
    );
    ctx.render(&[hexagon], CLEAR).expect("first frame");
    let first = left_half_of_frame(&ctx);

    for frame in 1..=20 {
        let arc = quad(Shape::progress_ring(frame as f32 / 20.0), 110.0)
            .to_instance(ctx.compositor_mut());
        ctx.render(&[arc], CLEAR)
            .expect("frame without the hexagon");
    }
    ctx.render(&[hexagon], CLEAR).expect("last frame");
    assert!(left_half_of_frame(&ctx) == first);
}

/// One frame of a hundred distinct arcs, past the table's first size of 64
/// rows: the table grows within the frame, and every arc draws its own
/// sweep, as it does alone.
#[test]
#[ignore = "requires GPU backend"]
fn a_frame_of_more_polygons_than_the_tables_first_size_draws_every_one() {
    const CELL: u32 = 20;
    const SIDE: u32 = 10;
    const EXTENT: u32 = CELL * SIDE;
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(EXTENT, EXTENT)))
        .expect("headless context");
    let arc = |ctx: &mut HeadlessContext, i: u32| {
        Quad::new()
            .at(((i % SIDE) * CELL) as f32, ((i / SIDE) * CELL) as f32)
            .size(CELL as f32, CELL as f32)
            .with_style(
                Style::new()
                    .shape(Shape::progress_ring((i + 1) as f32 / 100.0))
                    .background(Color::WHITE),
            )
            .to_instance(ctx.compositor_mut())
    };
    let cell = |pixels: &[u8], i: u32| -> Vec<u8> {
        let (x0, y0) = ((i % SIDE) * CELL, (i / SIDE) * CELL);
        (y0..y0 + CELL)
            .flat_map(|y| {
                let start = ((y * EXTENT + x0) * 4) as usize;
                pixels[start..start + (CELL * 4) as usize].to_vec()
            })
            .collect()
    };

    let all: Vec<_> = (0..SIDE * SIDE).map(|i| arc(&mut ctx, i)).collect();
    ctx.render(&all, CLEAR).expect("the frame of every arc");
    let together = ctx.read_pixels().expect("pixels");
    let distinct: std::collections::HashSet<Vec<u8>> =
        (0..SIDE * SIDE).map(|i| cell(&together, i)).collect();
    assert!(
        distinct.len() > 90,
        "the sweeps draw apart: {} distinct cells",
        distinct.len()
    );

    for i in 0..SIDE * SIDE {
        let alone = arc(&mut ctx, i);
        ctx.render(&[alone], CLEAR).expect("one arc");
        let pixels = ctx.read_pixels().expect("pixels");
        assert!(
            cell(&together, i) == cell(&pixels, i),
            "arc {i} drew differently among a hundred"
        );
    }
}

/// One frame whose polygons and polylines exceed `INITIAL_VERTEX_CAPACITY` (512
/// vertices): the flat vertex storage buffer grows within the frame, bind
/// groups rebuild, and every shape draws identically to drawing alone.
#[test]
#[ignore = "requires GPU backend"]
fn a_frame_past_the_vertex_tables_first_size_draws_every_shape() {
    use lumina::api::JoinStyle;

    const CELL: u32 = 40;
    const COLS: u32 = 4;
    const ROWS: u32 = 3;
    const COUNT: u32 = COLS * ROWS; // 12 distinct 64-vertex shapes = 768 > 512 vertices
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(
        CELL * COLS,
        CELL * ROWS,
    )))
    .expect("headless context");

    let make_shape = |i: u32| -> Shape {
        if i.is_multiple_of(2) {
            // Distinct 32-point star (64 vertices) with varying inner radius
            let inner = 0.25 + (i as f32) * 0.04;
            Shape::star(32, inner)
        } else {
            // Distinct 64-point sparkline polyline with varying phase
            let phase = i as f32 * 0.5;
            let pts: Vec<(f32, f32)> = (0..64)
                .map(|k| {
                    let t = k as f32 / 63.0;
                    let y = 0.5 + 0.35 * (t * std::f32::consts::TAU * 2.0 + phase).sin();
                    (0.05 + t * 0.9, y)
                })
                .collect();
            Shape::polyline(&pts, 2.5, JoinStyle::Round).expect("64-point polyline")
        }
    };
    let make_quad = |ctx: &mut HeadlessContext, i: u32| {
        Quad::new()
            .at(((i % COLS) * CELL) as f32, ((i / COLS) * CELL) as f32)
            .size(CELL as f32, CELL as f32)
            .with_style(Style::new().shape(make_shape(i)).background(Color::WHITE))
            .to_instance(ctx.compositor_mut())
    };
    let cell = |pixels: &[u8], i: u32| -> Vec<u8> {
        let width = CELL * COLS;
        let (x0, y0) = ((i % COLS) * CELL, (i / COLS) * CELL);
        (y0..y0 + CELL)
            .flat_map(|y| {
                let start = ((y * width + x0) * 4) as usize;
                pixels[start..start + (CELL * 4) as usize].to_vec()
            })
            .collect()
    };

    let all: Vec<_> = (0..COUNT).map(|i| make_quad(&mut ctx, i)).collect();
    ctx.render(&all, CLEAR)
        .expect("frame past INITIAL_VERTEX_CAPACITY");
    let together = ctx.read_pixels().expect("pixels");

    for i in 0..COUNT {
        let alone = make_quad(&mut ctx, i);
        ctx.render(&[alone], CLEAR).expect("single shape");
        let pixels = ctx.read_pixels().expect("pixels");
        assert!(
            cell(&together, i) == cell(&pixels, i),
            "shape {i} drew differently after vertex-table reallocation"
        );
    }
}
