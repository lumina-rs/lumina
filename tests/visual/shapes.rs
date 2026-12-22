//! Shape primitives through the SDF pass: ellipses, polygons (triangles,
//! regular polygons, stars, chevrons, arrows, callouts, polylines), lines
//! and arcs.
//!
//! Each shape is held to the CPU copy of the shader's distance field
//! (`common::silhouette`): pixels clear of its edge store the fill or the
//! background exactly, edge pixels a blend of the two, and the blends add up
//! to the shape's area, which a closed form gives wherever one exists. What
//! the distance field cannot vouch for, because it reads the same vertices
//! the GPU does, is checked against each shape's documented geometry: which
//! way a triangle points, where an arc sweeps, that a star is symmetric.
//! Every scene also goes to review (`lumina::testing::capture`).

use std::f32::consts::{PI, TAU};

use crate::common::area::{CLEAR_OF_EDGE, shoelace};
use crate::common::frame::{Frame, linear_rgb, stores};
use crate::common::silhouette::{
    Placed, Region, area, assert_coverage_is_area, assert_silhouette, blend_of, pixels,
};
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::testing::CompositorTestHarness;
use lumina::{
    CLASSIC_STAR_RATIO, CalloutConfig, CapStyle, Edge, JoinStyle, Shape, TriangleDirection,
};

const WHITE: [f32; 3] = [1.0; 3];

/// One headless compositor and the polygons registered on it.
struct Scene {
    harness: CompositorTestHarness,
}

impl Scene {
    fn new(width: u32, height: u32) -> Self {
        let harness =
            pollster::block_on(CompositorTestHarness::new(width, height)).expect("harness");
        Self { harness }
    }

    /// Registers `shape`'s polygon data, returning its id.
    fn polygon(&mut self, shape: &Shape) -> u32 {
        self.harness
            .compositor_mut()
            .polygons_mut()
            .expect("polygon buffer")
            .add_shape(shape)
    }

    /// The quad that draws `placed` in `color`, its polygon data registered.
    fn quad(&mut self, placed: &Placed, color: Color) -> QuadInstance {
        let polygon = self.polygon(&placed.shape);
        quad(placed, color, polygon)
    }

    /// Draws `quads` over `clear`, a linear-light colour.
    fn render(&mut self, quads: &[QuadInstance], clear: [f32; 3]) -> Frame {
        let [r, g, b] = clear.map(f64::from);
        let pixels = self
            .harness
            .render_simple(quads, wgpu::Color { r, g, b, a: 1.0 })
            .expect("frame renders");
        let (width, height) = self.harness.dimensions();
        Frame::new(pixels, width, height)
    }
}

/// The quad that draws `placed` in `color` from the polygon data `polygon`.
fn quad(placed: &Placed, color: Color, polygon: u32) -> QuadInstance {
    let [x, y, w, h] = placed.rect;
    QuadInstance::new()
        .at(x, y)
        .size(w, h)
        .color(color)
        .corner_radii(placed.radii)
        .with_shape_type(placed.shape.shape_type_id())
        .with_polygon(polygon)
        .with_vertex_count(placed.shape.vertex_count().min(u8::MAX as usize) as u8)
}

/// A line of mirror symmetry on the pixel grid.
#[derive(Debug, Clone, Copy)]
enum Mirror {
    /// The vertical line `x = a`, a pixel boundary.
    Vertical(u32),
    /// The horizontal line `y = a`.
    Horizontal(u32),
    /// The diagonal through the region's top-left corner, swapping x and y.
    Diagonal,
}

/// Asserts that `region` reads the same as its mirror image across `mirror`,
/// to within two levels: the GPU interpolates and differentiates the two
/// halves through different pixels, which can move an edge pixel's coverage
/// by a few thousandths (two of the six-point star's pixels, mirrored, differ
/// by 0.006), while a shape mirrored wrong moves whole edges.
fn assert_mirror_symmetric(frame: &Frame, region: Region, mirror: Mirror, what: &str) {
    let [x0, y0, x1, y1] = region;
    let image = |x: u32, y: u32| -> Option<(u32, u32)> {
        let (mx, my) = match mirror {
            Mirror::Vertical(a) => ((2 * a).checked_sub(x + 1)?, y),
            Mirror::Horizontal(a) => (x, (2 * a).checked_sub(y + 1)?),
            Mirror::Diagonal => (x0 + (y - y0), y0 + (x - x0)),
        };
        ((x0..x1).contains(&mx) && (y0..y1).contains(&my)).then_some((mx, my))
    };
    let mut worst = (0, (0, 0));
    for (x, y) in pixels(region) {
        let Some((mx, my)) = image(x, y) else {
            continue;
        };
        let (a, b) = (frame.at(x, y), frame.at(mx, my));
        let off = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
        if off > worst.0 {
            worst = (off, (x, y));
        }
    }
    assert!(
        worst.0 <= 2,
        "{what}: not symmetric across {mirror:?}; ({}, {}) differs from its mirror image by \
         {} levels",
        worst.1.0,
        worst.1.1,
        worst.0
    );
}

/// Asserts that the pixel holding each point stores `expected`, to within a
/// level.
fn assert_pixels_store(frame: &Frame, points: &[(f32, f32)], expected: [f32; 3], what: &str) {
    for &(x, y) in points {
        let (px, py) = (x.floor() as u32, y.floor() as u32);
        assert!(
            stores(frame.at(px, py), expected),
            "{what}: ({px}, {py}) stores {:?}, not linear {expected:?}",
            frame.at(px, py)
        );
    }
}

/// The coverage of `fill` over `background` summed along `run`, and the
/// coverage-weighted mean position along it: a stroke's width and centre.
fn stroke_across(
    frame: &Frame,
    run: impl Iterator<Item = ((u32, u32), f32)>,
    fill: [f32; 3],
    background: [f32; 3],
) -> (f32, f32) {
    let (covered, moment) = run.fold((0.0, 0.0), |(c, m), ((x, y), position)| {
        let a = blend_of(frame.linear(x, y), fill, background);
        (c + a, m + a * position)
    });
    (covered, moment / covered)
}

/// Asserts what [`assert_silhouette`] does, with the coverage held to the
/// closed-form `area` as well as to the distance field's own.
fn assert_shape(frame: &Frame, placed: &Placed, fill: [f32; 3], area: f32, what: &str) {
    assert_silhouette(frame, placed, fill, WHITE, what);
    assert_coverage_is_area(
        frame,
        placed.region(frame),
        |p| placed.distance(p),
        (fill, WHITE),
        area,
        what,
    );
}

/// Draws each `(shape, rect, color)` over white.
fn draw<'a>(scene: &mut Scene, shapes: impl IntoIterator<Item = (&'a Placed, Color)>) -> Frame {
    let quads: Vec<_> = shapes
        .into_iter()
        .map(|(shape, color)| scene.quad(shape, color))
        .collect();
    scene.render(&quads, WHITE)
}

fn check_ellipses_fill_their_bounds(scene: &mut Scene) {
    let shapes = [
        (
            [50.0, 50.0, 100.0, 100.0],
            Color::rgb(77, 153, 230),
            "circle",
        ),
        (
            [200.0, 50.0, 150.0, 80.0],
            Color::rgb(230, 102, 77),
            "horizontal oval",
        ),
        (
            [100.0, 180.0, 80.0, 100.0],
            Color::rgb(102, 204, 102),
            "vertical oval",
        ),
    ]
    .map(|(rect, color, what)| (Placed::new(Shape::Ellipse, rect), color, what));
    let frame = draw(
        scene,
        shapes.iter().map(|(shape, color, _)| (shape, *color)),
    );
    frame.capture("shapes/ellipse");

    for (shape, color, what) in &shapes {
        let [x, y, w, h] = shape.rect;
        assert_shape(
            &frame,
            shape,
            linear_rgb(*color),
            PI * w / 2.0 * h / 2.0,
            what,
        );
        let region = shape.region(&frame);
        let (cx, cy) = ((x + w / 2.0) as u32, (y + h / 2.0) as u32);
        assert_mirror_symmetric(&frame, region, Mirror::Vertical(cx), what);
        assert_mirror_symmetric(&frame, region, Mirror::Horizontal(cy), what);
    }
}

fn check_triangles_point_their_way(scene: &mut Scene) {
    let triangles = [
        (TriangleDirection::Up, Color::rgb(230, 77, 77)),
        (TriangleDirection::Down, Color::rgb(77, 230, 77)),
        (TriangleDirection::Left, Color::rgb(77, 77, 230)),
        (TriangleDirection::Right, Color::rgb(230, 230, 77)),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (direction, color))| {
        let rect = [30.0 + i as f32 * 120.0, 100.0, 80.0, 80.0];
        (
            direction,
            Placed::new(Shape::triangle(direction), rect),
            color,
        )
    })
    .collect::<Vec<_>>();
    let frame = draw(
        scene,
        triangles.iter().map(|(_, shape, color)| (shape, *color)),
    );
    frame.capture("shapes/triangles");

    for (direction, shape, color) in &triangles {
        let what = format!("{direction:?} triangle");
        let fill = linear_rgb(*color);
        assert_shape(&frame, shape, fill, shoelace(&shape.vertices()), &what);

        // The apex, 3.5 px in from the edge it points at, is covered, and the
        // corners on either side of it are not.
        let [x, y, w, h] = shape.rect;
        let (near, far) = (3.5, 76.5);
        let (apex, beside, mirror) = match direction {
            TriangleDirection::Up => (
                (x + w / 2.0, y + near),
                [(x + near, y + near), (x + far, y + near)],
                Mirror::Vertical((x + w / 2.0) as u32),
            ),
            TriangleDirection::Down => (
                (x + w / 2.0, y + far),
                [(x + near, y + far), (x + far, y + far)],
                Mirror::Vertical((x + w / 2.0) as u32),
            ),
            TriangleDirection::Left => (
                (x + near, y + h / 2.0),
                [(x + near, y + near), (x + near, y + far)],
                Mirror::Horizontal((y + h / 2.0) as u32),
            ),
            TriangleDirection::Right => (
                (x + far, y + h / 2.0),
                [(x + far, y + near), (x + far, y + far)],
                Mirror::Horizontal((y + h / 2.0) as u32),
            ),
        };
        assert_pixels_store(&frame, &[apex], fill, &format!("{what}'s apex"));
        assert_pixels_store(&frame, &beside, WHITE, &format!("{what}'s apex side"));
        assert_mirror_symmetric(&frame, shape.region(&frame), mirror, &what);
    }
}

/// Draws each shape in a 100 × 100 cell, 150 px apart along a 500 × 200
/// frame, and checks its silhouette, its shoelace area, and its symmetry
/// about the cell's vertical axis, horizontal axis unless `vertical_only`
/// names it, and diagonal if `diagonal` does.
fn assert_regular_shapes(
    scene: &mut Scene,
    shapes: [(Shape, Color, &str); 3],
    (vertical_only, diagonal): (&[&str], &[&str]),
    capture: &str,
) {
    let mut i = 0.0;
    let placed = shapes.map(|(shape, color, what)| {
        let rect = [50.0 + i * 150.0, 50.0, 100.0, 100.0];
        i += 1.0;
        (Placed::new(shape, rect), color, what)
    });
    let frame = draw(
        scene,
        placed.iter().map(|(shape, color, _)| (shape, *color)),
    );
    frame.capture(capture);

    for (shape, color, what) in &placed {
        assert_shape(
            &frame,
            shape,
            linear_rgb(*color),
            shoelace(&shape.vertices()),
            what,
        );
        let [x, y] = [shape.rect[0] as u32, shape.rect[1] as u32];
        let cell = [x, y, x + 100, y + 100];
        assert_mirror_symmetric(&frame, cell, Mirror::Vertical(x + 50), what);
        if !vertical_only.contains(what) {
            assert_mirror_symmetric(&frame, cell, Mirror::Horizontal(y + 50), what);
        }
        if diagonal.contains(what) {
            assert_mirror_symmetric(&frame, cell, Mirror::Diagonal, what);
        }
    }
}

fn check_regular_polygons_draw_their_vertices(scene: &mut Scene) {
    assert_regular_shapes(
        scene,
        [
            (Shape::hexagon(), Color::rgb(102, 179, 77), "hexagon"),
            (Shape::octagon(), Color::rgb(179, 77, 128), "octagon"),
            (Shape::diamond(), Color::rgb(77, 128, 204), "diamond"),
        ],
        (&[], &["octagon", "diamond"]),
        "shapes/polygons",
    );
}

fn check_stars_draw_their_points(scene: &mut Scene) {
    assert_regular_shapes(
        scene,
        [
            (
                Shape::star(5, CLASSIC_STAR_RATIO),
                Color::rgb(242, 204, 51),
                "five-point star",
            ),
            (
                Shape::star(6, 0.5),
                Color::rgb(230, 128, 51),
                "six-point star",
            ),
            (
                Shape::star(4, 0.4),
                Color::rgb(204, 77, 153),
                "four-point star",
            ),
        ],
        (&["five-point star"], &["four-point star"]),
        "shapes/stars",
    );
}

/// Line thickness is given in pixels, apart from the element's bounds, so a
/// 4 px line keeps 4 px across any canvas and at any angle.
fn check_lines_keep_their_thickness_at_any_angle(scene: &mut Scene) {
    let thickness = 4.0;
    let lines = [
        (
            Shape::line_horizontal(),
            [50.0, 30.0, 200.0, 20.0],
            Color::rgb(128, 128, 153),
            "horizontal line",
        ),
        (
            Shape::line_vertical(),
            [340.0, 30.0, 20.0, 150.0],
            Color::rgb(102, 179, 102),
            "vertical line",
        ),
        (
            Shape::line_diagonal_down(),
            [50.0, 100.0, 120.0, 120.0],
            Color::rgb(179, 102, 128),
            "diagonal down",
        ),
        (
            Shape::line_diagonal_up(),
            [200.0, 100.0, 120.0, 120.0],
            Color::rgb(128, 102, 179),
            "diagonal up",
        ),
    ]
    .map(|(shape, rect, color, what)| (Placed::new(shape.thickness(thickness), rect), color, what));
    let frame = draw(scene, lines.iter().map(|(shape, color, _)| (shape, *color)));
    frame.capture("shapes/lines");

    // A line runs between its canvas's edges, which cut its round caps off:
    // a straight one covers its length times its thickness, and a diagonal
    // across a 120 px square loses the corners of its strip that lie outside
    // it, 120² − (120 − t/√2)².
    let diagonal = 120.0_f32.powi(2) - (120.0 - thickness / 2.0_f32.sqrt()).powi(2);
    let areas = [200.0 * thickness, 150.0 * thickness, diagonal, diagonal];
    for ((shape, color, what), area) in lines.iter().zip(areas) {
        assert_shape(&frame, shape, linear_rgb(*color), area, what);
    }

    // Every column the horizontal line crosses holds 4 px of it, centred on
    // its canvas's middle row, and every row of the vertical one likewise.
    let [(_, horizontal, _), (_, vertical, _), ..] = &lines;
    let (horizontal, vertical) = (*horizontal, *vertical);
    for x in 50..250 {
        let column = (28..52).map(|y| ((x, y), y as f32 + 0.5));
        let (width, centre) = stroke_across(&frame, column, linear_rgb(horizontal), WHITE);
        assert!(
            (width - thickness).abs() < 0.05 && (centre - 40.0).abs() < 0.05,
            "column {x} holds {width:.3} px of the horizontal line around y = {centre:.3}, not \
             {thickness} px around 40"
        );
    }
    for y in 30..180 {
        let row = (338..362).map(|x| ((x, y), x as f32 + 0.5));
        let (width, centre) = stroke_across(&frame, row, linear_rgb(vertical), WHITE);
        assert!(
            (width - thickness).abs() < 0.05 && (centre - 350.0).abs() < 0.05,
            "row {y} holds {width:.3} px of the vertical line around x = {centre:.3}, not \
             {thickness} px around 350"
        );
    }
}

/// The point `inset` px inside edge `edge` of `rect`, a fraction `along` of
/// the way along it from its left or top end, as `CalloutConfig` positions
/// its pointer.
fn inside_edge(rect: [f32; 4], edge: Edge, along: f32, inset: f32) -> (f32, f32) {
    let [x, y, w, h] = rect;
    match edge {
        Edge::Top => (x + along * w, y + inset),
        Edge::Bottom => (x + along * w, y + h - inset),
        Edge::Left => (x + inset, y + along * h),
        Edge::Right => (x + w - inset, y + along * h),
    }
}

fn check_callouts_point_from_their_edge(scene: &mut Scene) {
    let (w, h) = (130.0, 100.0);
    let callouts = [
        (Edge::Top, 50.0, 50.0, Color::rgb(51, 51, 64)),
        (Edge::Bottom, 200.0, 50.0, Color::rgb(38, 64, 89)),
        (Edge::Left, 350.0, 50.0, Color::rgb(64, 51, 77)),
        (Edge::Right, 50.0, 220.0, Color::rgb(77, 64, 51)),
    ]
    .map(|(edge, x, y, color)| {
        let shape = CalloutConfig::new(edge)
            .position(0.5)
            .pointer_size(15.0, 10.0)
            .build(w, h);
        (edge, Placed::new(shape, [x, y, w, h]), color)
    });
    let frame = draw(
        scene,
        callouts.iter().map(|(_, shape, color)| (shape, *color)),
    );
    frame.capture("shapes/callouts");

    for &(edge, ref shape, color) in &callouts {
        let what = format!("callout pointing {edge:?}");
        let fill = linear_rgb(color);
        assert_shape(&frame, shape, fill, shoelace(&shape.vertices()), &what);

        // Along the pointer's edge only the pointer reaches the bounds: 3.5 px
        // in, the middle is covered and the ends are not. The opposite edge
        // is the body's, covered end to end.
        let opposite = match edge {
            Edge::Top => Edge::Bottom,
            Edge::Bottom => Edge::Top,
            Edge::Left => Edge::Right,
            Edge::Right => Edge::Left,
        };
        for (side, ends_store) in [(edge, WHITE), (opposite, fill)] {
            let middle = inside_edge(shape.rect, side, 0.5, 3.5);
            let ends = [0.04, 0.96].map(|along| inside_edge(shape.rect, side, along, 3.5));
            assert_pixels_store(&frame, &[middle], fill, &format!("{what}, {side:?} middle"));
            assert_pixels_store(&frame, &ends, ends_store, &format!("{what}, {side:?} ends"));
        }
    }
}

/// Rounded callouts sized for their element: `build(w, h)` keeps one pointer
/// shape whatever the edge, so the four centred pointers cover one area, the
/// area of the pointer the distance field draws.
fn check_rounded_callouts_share_one_pointer_shape(scene: &mut Scene) {
    let (pointer_width, pointer_height) = (10.0, 12.0);
    let callouts = [
        (Edge::Bottom, 0.5, 8.0, 30.0, 30.0, Color::rgb(51, 128, 204)),
        (Edge::Top, 0.5, 8.0, 210.0, 40.0, Color::rgb(204, 77, 102)),
        (
            Edge::Bottom,
            0.3,
            6.0,
            390.0,
            30.0,
            Color::rgb(77, 179, 102),
        ),
        (Edge::Left, 0.5, 8.0, 30.0, 170.0, Color::rgb(153, 102, 204)),
        (
            Edge::Right,
            0.5,
            8.0,
            210.0,
            170.0,
            Color::rgb(204, 153, 51),
        ),
    ]
    .map(|(edge, position, radius, x, y, color)| {
        let shape = CalloutConfig::new(edge)
            .position(position)
            .pointer_size(pointer_width, pointer_height)
            .corner_radius(radius)
            .build(150.0, 100.0);
        (
            edge,
            position,
            Placed::new(shape, [x, y, 150.0, 100.0]),
            color,
        )
    });
    let frame = draw(
        scene,
        callouts.iter().map(|(.., shape, color)| (shape, *color)),
    );
    frame.capture("shapes/callouts_rounded");

    let mut pointers = Vec::new();
    for &(edge, position, ref shape, color) in &callouts {
        let what = format!("rounded callout pointing {edge:?} at {position}");
        let fill = linear_rgb(color);
        assert_silhouette(&frame, shape, fill, WHITE, &what);

        // The pointer, 9.5 px in from the bounds where the position puts its
        // tip (whose rounding takes up to 6.4 px off the point), is covered;
        // the bounds' corners, cut by the body's radius, are not.
        let tip = inside_edge(shape.rect, edge, position, 9.5);
        assert_pixels_store(&frame, &[tip], fill, &format!("{what}'s tip"));
        let [x, y, w, h] = shape.rect;
        let corners = [
            (x + 0.5, y + 0.5),
            (x + w - 0.5, y + 0.5),
            (x + w - 0.5, y + h - 0.5),
            (x + 0.5, y + h - 0.5),
        ];
        assert_pixels_store(&frame, &corners, WHITE, &format!("{what}'s corners"));

        // The pointer is all the shape draws past the body's edge.
        if position == 0.5 {
            let [x, y, w, h] = shape.rect.map(|v| v as u32);
            let p = pointer_height as u32;
            let past_body = match edge {
                Edge::Top => [x, y - 2, x + w, y + p],
                Edge::Bottom => [x, y + h - p, x + w, y + h + 2],
                Edge::Left => [x - 2, y, x + p, y + h],
                Edge::Right => [x + w - p, y, x + w + 2, y + h],
            };
            let covered: f32 = pixels(past_body)
                .map(|(px, py)| blend_of(frame.linear(px, py), fill, WHITE))
                .sum();
            pointers.push((edge, covered, area(past_body, |p| shape.distance(p))));
        }
    }
    let (first, first_covers, pointer) = pointers[0];
    for (edge, covered, _) in pointers {
        assert!(
            (covered - first_covers).abs() < 0.5 && (covered - pointer).abs() < 0.5,
            "the {edge:?} pointer covers {covered:.2} px² and the {first:?} one \
             {first_covers:.2}, where the pointer's area is {pointer:.2}"
        );
    }
}

fn check_chevrons_and_arrows_point_their_way(scene: &mut Scene) {
    let mut i = 0.0;
    let shapes = [
        (
            Shape::chevron(TriangleDirection::Right, 0.4),
            Color::rgb(77, 179, 230),
            "chevron right",
        ),
        (
            Shape::arrow(TriangleDirection::Right, 0.5),
            Color::rgb(230, 153, 51),
            "arrow right",
        ),
        (
            Shape::chevron(TriangleDirection::Down, 0.3),
            Color::rgb(153, 77, 204),
            "chevron down",
        ),
    ]
    .map(|(shape, color, what)| {
        let rect = [50.0 + i * 150.0, 50.0, 100.0, 100.0];
        i += 1.0;
        (Placed::new(shape, rect), color, what)
    });
    let frame = draw(
        scene,
        shapes.iter().map(|(shape, color, _)| (shape, *color)),
    );
    frame.capture("shapes/arrows");

    for (shape, color, what) in &shapes {
        let fill = linear_rgb(*color);
        assert_shape(&frame, shape, fill, shoelace(&shape.vertices()), what);

        // The tip, 3.5 px in from the edge it points at, is covered. Across
        // from it a chevron leaves its notch open and an arrow has its tail.
        let [x, y, w, h] = shape.rect;
        let cell = [x as u32, y as u32, (x + w) as u32, (y + h) as u32];
        let (tip, back, mirror) = if *what == "chevron down" {
            let axis = x + w / 2.0;
            (
                (axis, y + h - 3.5),
                (axis, y + 3.5),
                Mirror::Vertical(axis as u32),
            )
        } else {
            let axis = y + h / 2.0;
            (
                (x + w - 3.5, axis),
                (x + 3.5, axis),
                Mirror::Horizontal(axis as u32),
            )
        };
        assert_pixels_store(&frame, &[tip], fill, &format!("{what}'s tip"));
        let back_stores = if *what == "arrow right" { fill } else { WHITE };
        assert_pixels_store(&frame, &[back], back_stores, &format!("{what}'s back"));
        assert_mirror_symmetric(&frame, cell, mirror, what);
    }
}

/// Five polylines in a 500 × 300 frame: a step, a zigzag, an L, a U and a
/// flow-chart arrow.
fn polylines() -> [(Placed, Color, &'static str); 5] {
    let polyline = |points: &[(f32, f32)], width| {
        Shape::polyline(points, width, JoinStyle::Miter).expect("a valid polyline")
    };
    [
        (
            polyline(&[(0.0, 0.5), (0.3, 0.5), (0.3, 0.0), (1.0, 0.0)], 8.0),
            [30.0, 30.0, 150.0, 80.0],
            Color::rgb(102, 179, 230),
            "step",
        ),
        (
            polyline(
                &[(0.0, 1.0), (0.25, 0.0), (0.5, 1.0), (0.75, 0.0), (1.0, 1.0)],
                6.0,
            ),
            [220.0, 30.0, 200.0, 80.0],
            Color::rgb(230, 128, 77),
            "zigzag",
        ),
        (
            polyline(&[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0)], 10.0),
            [30.0, 150.0, 100.0, 100.0],
            Color::rgb(128, 204, 102),
            "L",
        ),
        (
            polyline(&[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)], 8.0),
            [170.0, 150.0, 120.0, 100.0],
            Color::rgb(179, 102, 204),
            "U",
        ),
        (
            polyline(
                &[
                    (0.0, 0.5),
                    (0.7, 0.5),
                    (0.7, 0.0),
                    (1.0, 0.5),
                    (0.7, 1.0),
                    (0.7, 0.5),
                ],
                6.0,
            ),
            [330.0, 150.0, 140.0, 100.0],
            Color::rgb(230, 179, 51),
            "flow arrow",
        ),
    ]
    .map(|(shape, rect, color, what)| (Placed::new(shape, rect), color, what))
}

/// Polylines stroke into filled polygons, and like every polygon each is cut
/// by its element's bounds, so a stroke along the bounds shows only its inner
/// half.
fn check_polylines_are_cut_by_their_bounds(scene: &mut Scene) {
    let paths = polylines();
    let frame = draw(scene, paths.iter().map(|(shape, color, _)| (shape, *color)));
    frame.capture("shapes/polylines");

    for (shape, color, what) in &paths {
        assert_silhouette(&frame, shape, linear_rgb(*color), WHITE, what);
    }
}

/// Three identical 90° L-corners rendered with `Miter`, `Round`, and `Bevel`
/// joins: probes along the outer corner's 45° diagonal distinguish all three
/// styles pixel-by-pixel (Miter > Round > Bevel).
fn check_polyline_joins_distinguish_miter_round_and_bevel(scene: &mut Scene) {
    let pts = &[(0.1, 0.5), (0.5, 0.5), (0.5, 0.9)];
    let width = 30.0; // 30 logical px on 150×150 box (half_width = 15 px = 0.10 normalized)
    let color = Color::rgb(52, 132, 224);
    let specs = [
        (JoinStyle::Miter, [30.0, 100.0, 150.0, 150.0], "miter"),
        (JoinStyle::Round, [225.0, 100.0, 150.0, 150.0], "round"),
        (JoinStyle::Bevel, [420.0, 100.0, 150.0, 150.0], "bevel"),
    ];
    let placed: Vec<(Placed, Color, &'static str)> = specs
        .iter()
        .map(|&(join, rect, name)| {
            let shape = Shape::polyline(pts, width, join).expect("valid L polyline");
            (Placed::new(shape, rect), color, name)
        })
        .collect();

    let frame = draw(scene, placed.iter().map(|(s, c, _)| (s, *c)));
    frame.capture("shapes/polyline_joins");

    let is_filled = |x: u32, y: u32| -> bool {
        let [r, _, b, _] = frame.at(x, y);
        u16::from(b) > u16::from(r) + 40
    };

    // Normalized diagonal offsets from the corner vertex (0.5, 0.5) toward the
    // outer miter tip (0.6, 0.4) on each 150x150 box:
    // - (0.58, 0.42): distance 0.113 > half_width (0.10) -> Miter only
    // - (0.56, 0.44): distance 0.085 < 0.10, > bevel (0.0707) -> Miter + Round
    // - (0.52, 0.48): distance 0.028 < bevel (0.0707) -> all three
    let probe = |rect: [f32; 4], nx: f32, ny: f32| -> (u32, u32) {
        (
            (rect[0] + nx * rect[2]).round() as u32,
            (rect[1] + ny * rect[3]).round() as u32,
        )
    };

    for &(join, rect, name) in &specs {
        let (tx, ty) = probe(rect, 0.58, 0.42);
        let (ax, ay) = probe(rect, 0.56, 0.44);
        let (bx, by) = probe(rect, 0.52, 0.48);

        assert!(is_filled(bx, by), "{name}: inside bevel must be filled");
        match join {
            JoinStyle::Miter => {
                assert!(is_filled(ax, ay), "miter: arc zone must be filled");
                assert!(is_filled(tx, ty), "miter: outer tip must be filled");
            }
            JoinStyle::Round => {
                assert!(is_filled(ax, ay), "round: inside radius arc must be filled");
                assert!(
                    !is_filled(tx, ty),
                    "round: outside radius arc must be empty"
                );
            }
            JoinStyle::Bevel => {
                assert!(!is_filled(ax, ay), "bevel: outside flat cut must be empty");
                assert!(!is_filled(tx, ty), "bevel: outer tip must be empty");
            }
        }
    }
}

/// Unified GPU-evaluated `Shape::polyline` renders a uniform logical-pixel
/// stroke width on a 3:1 non-square element (horizontal and vertical legs both
/// measure `12 ± 1 px`) without needing build-time element dimensions.
fn check_polyline_keeps_uniform_width_on_non_square_box(scene: &mut Scene) {
    let rect = [40.0, 120.0, 240.0, 80.0];
    let stroke_px = 12.0;
    let color = Color::rgb(46, 134, 193);
    let shape = Shape::polyline(
        &[(0.1, 0.5), (0.5, 0.5), (0.5, 0.85)],
        stroke_px,
        JoinStyle::Round,
    )
    .expect("valid polyline");
    let placed = Placed::new(shape, rect);

    let frame = draw(scene, [(&placed, color)]);
    frame.capture("shapes/polyline_non_square");
    assert_silhouette(&frame, &placed, linear_rgb(color), WHITE, "polyline 3:1");

    let is_filled = |x: u32, y: u32| -> bool {
        let [r, _, b, _] = frame.at(x, y);
        u16::from(b) > u16::from(r) + 40
    };

    // Vertical scan across horizontal leg at x = 40 + 60 = 100 (center y = 160).
    let horiz_leg_px = (120u32..200).filter(|&y| is_filled(100, y)).count();
    // Horizontal scan across vertical leg at y = 120 + 58 = 178 (center x = 160).
    let vert_leg_px = (120u32..200).filter(|&x| is_filled(x, 178)).count();

    assert!(
        (11..=13).contains(&horiz_leg_px),
        "horizontal leg should be ~12 px thick, got {horiz_leg_px} px"
    );
    assert!(
        (11..=13).contains(&vert_leg_px),
        "vertical leg should be ~12 px thick (no 3:1 aspect stretch), got {vert_leg_px} px"
    );
    assert!(
        horiz_leg_px.abs_diff(vert_leg_px) <= 1,
        "horizontal ({horiz_leg_px} px) and vertical ({vert_leg_px} px) legs must match"
    );
}

/// Polygons with >24 vertices (48-gon and 32-point star = 64 vertices) and a
/// 64-point sparkline polyline render through the flat GPU vertex buffer and
/// match their CPU reference silhouettes pixel-for-pixel.
fn check_high_vertex_polygon_and_sparkline_polyline(scene: &mut Scene) {
    let poly48 = Placed::new(Shape::regular_polygon(48), [30.0, 30.0, 140.0, 140.0]);
    let star32 = Placed::new(Shape::star(32, 0.55), [220.0, 30.0, 140.0, 140.0]);
    let spark_pts: Vec<(f32, f32)> = (0..64)
        .map(|i| {
            let t = i as f32 / 63.0;
            let y = 0.5 + 0.35 * (t * TAU * 2.5).sin();
            (0.04 + 0.92 * t, y)
        })
        .collect();
    let sparkline = Placed::new(
        Shape::polyline(&spark_pts, 6.0, JoinStyle::Round).expect("64-point sparkline"),
        [30.0, 220.0, 520.0, 130.0],
    );

    let c1 = Color::rgb(72, 149, 239);
    let c2 = Color::rgb(247, 127, 0);
    let c3 = Color::rgb(42, 157, 143);
    let frame = draw(scene, [(&poly48, c1), (&star32, c2), (&sparkline, c3)]);
    frame.capture("shapes/high_vertex_and_sparkline");

    assert_silhouette(&frame, &poly48, linear_rgb(c1), WHITE, "48-gon");
    assert_silhouette(&frame, &star32, linear_rgb(c2), WHITE, "32-point star");
    assert_silhouette(
        &frame,
        &sparkline,
        linear_rgb(c3),
        WHITE,
        "64-point sparkline",
    );
}

/// Every shape primitive (ellipses, triangles, regular polygons, stars, lines,
/// callouts, rounded callouts, chevrons/arrows, polylines, and arcs) matches
/// its documented geometry and area on one shared 600 × 400 harness.
#[test]
#[ignore = "requires GPU backend"]
fn shape_primitives_match_their_geometry() {
    let mut scene = Scene::new(600, 400);
    check_ellipses_fill_their_bounds(&mut scene);
    check_triangles_point_their_way(&mut scene);
    check_regular_polygons_draw_their_vertices(&mut scene);
    check_stars_draw_their_points(&mut scene);
    check_lines_keep_their_thickness_at_any_angle(&mut scene);
    check_callouts_point_from_their_edge(&mut scene);
    check_rounded_callouts_share_one_pointer_shape(&mut scene);
    check_chevrons_and_arrows_point_their_way(&mut scene);
    check_polylines_are_cut_by_their_bounds(&mut scene);
    check_polyline_joins_distinguish_miter_round_and_bevel(&mut scene);
    check_polyline_keeps_uniform_width_on_non_square_box(&mut scene);
    check_high_vertex_polygon_and_sparkline_polyline(&mut scene);
    check_arcs_sweep_clockwise_from_twelve(&mut scene);
}

/// Every shape type in one instanced draw, with the star's polygon shared by
/// three quads: each draws its own shape over the card.
#[test]
#[ignore = "requires GPU backend"]
fn every_shape_type_draws_in_one_batch() {
    let mut scene = Scene::new(600, 400);
    let clear = linear_rgb(Color::rgb(89, 89, 97));
    let card = Placed::rounded([20.0, 20.0, 560.0, 360.0], [12.0; 4]);
    let card_color = Color::rgb(38, 38, 46);
    let star = Shape::star(5, CLASSIC_STAR_RATIO);
    let star_color = Color::rgb(242, 204, 51);
    let shapes = [
        (
            Placed::new(Shape::Ellipse, [40.0, 40.0, 60.0, 60.0]),
            Color::rgb(102, 153, 230),
            "avatar",
        ),
        (
            Placed::new(
                Shape::triangle(TriangleDirection::Down),
                [520.0, 55.0, 30.0, 20.0],
            ),
            Color::rgb(153, 153, 179),
            "dropdown triangle",
        ),
        (
            Placed::new(Shape::hexagon(), [480.0, 150.0, 80.0, 80.0]),
            Color::rgb(77, 179, 128),
            "hexagon",
        ),
        (
            Placed::new(
                Shape::line_horizontal().thickness(2.0),
                [40.0, 130.0, 520.0, 10.0],
            ),
            Color::rgb(77, 77, 89),
            "separator",
        ),
    ];
    let stars = [40.0, 85.0, 130.0].map(|x| Placed::new(star.clone(), [x, 300.0, 40.0, 40.0]));

    let mut quads = vec![scene.quad(&card, card_color)];
    quads.extend(
        shapes
            .iter()
            .map(|(shape, color, _)| scene.quad(shape, *color)),
    );
    let star_polygon = scene.polygon(&star);
    quads.extend(
        stars
            .iter()
            .map(|shape| quad(shape, star_color, star_polygon)),
    );
    let frame = scene.render(&quads, clear);
    frame.capture("shapes/mixed");

    // The card shows wherever it is clear of every shape on it, and the
    // clear colour wherever the frame is clear of the card.
    let card_fill = linear_rgb(card_color);
    let all: Vec<&Placed> = shapes
        .iter()
        .map(|(shape, ..)| shape)
        .chain(stars.iter())
        .collect();
    frame.assert_stores(1, "the card", |x, y| {
        let on_card = card.at_pixel(x, y);
        let nearest = all
            .iter()
            .map(|s| s.at_pixel(x, y))
            .fold(f32::INFINITY, f32::min);
        if on_card > CLEAR_OF_EDGE {
            Some(clear)
        } else {
            (on_card < -CLEAR_OF_EDGE && nearest > CLEAR_OF_EDGE).then_some(card_fill)
        }
    });
    for (shape, color, what) in &shapes {
        assert_silhouette(&frame, shape, linear_rgb(*color), card_fill, what);
    }
    for (i, shape) in stars.iter().enumerate() {
        let what = format!("star {}", i + 1);
        assert_silhouette(&frame, shape, linear_rgb(star_color), card_fill, &what);
    }
}

/// Arcs measure angles clockwise from 12 o'clock and radii as fractions of
/// half the element's smaller side. Each is drawn at the angle its
/// documentation puts it, halfway across its band, and leaves open the angle
/// across from it, both written out in degrees rather than read back from
/// the shape.
fn check_arcs_sweep_clockwise_from_twelve(scene: &mut Scene) {
    let arcs = [
        (
            Shape::progress_ring(0.75),
            [50.0, 30.0],
            Color::rgb(77, 179, 230),
            "75% progress ring",
            (135.0, Some(315.0)),
        ),
        (
            Shape::arc(0.0, TAU, 0.8, 1.0),
            [180.0, 30.0],
            Color::rgb(230, 128, 77),
            "full ring",
            (0.0, None),
        ),
        (
            Shape::pie_slice(0.0, TAU / 4.0),
            [310.0, 30.0],
            Color::rgb(128, 204, 102),
            "quarter pie",
            (45.0, Some(225.0)),
        ),
        (
            Shape::semicircle(TriangleDirection::Down),
            [440.0, 30.0],
            Color::rgb(204, 102, 179),
            "semicircle with its flat edge down",
            (0.0, Some(180.0)),
        ),
        (
            Shape::arc(-TAU * 3.0 / 8.0, TAU * 3.0 / 4.0, 0.85, 1.0),
            [50.0, 170.0],
            Color::rgb(153, 153, 230),
            "gauge",
            (0.0, Some(180.0)),
        ),
        (
            Shape::arc(0.0, PI, 0.6, 1.0),
            [180.0, 170.0],
            Color::rgb(230, 204, 77),
            "half ring",
            (90.0, Some(270.0)),
        ),
        (
            Shape::arc(0.0, TAU / 12.0, 0.0, 1.0),
            [310.0, 170.0],
            Color::rgb(102, 230, 179),
            "wedge",
            (15.0, Some(195.0)),
        ),
        (
            Shape::arc(0.0, TAU * 0.9, 0.7, 1.0),
            [440.0, 170.0],
            Color::rgb(230, 102, 102),
            "90% ring",
            (162.0, Some(342.0)),
        ),
    ]
    .map(|(shape, [x, y], color, what, angles)| {
        (
            Placed::new(shape, [x, y, 100.0, 100.0]),
            color,
            what,
            angles,
        )
    });
    let frame = draw(scene, arcs.iter().map(|(shape, color, ..)| (shape, *color)));
    frame.capture("shapes/arcs");

    for (shape, color, what, (drawn, open)) in &arcs {
        let Shape::Arc {
            sweep_angle,
            inner_radius,
            outer_radius,
            ..
        } = shape.shape
        else {
            panic!("{what} is an arc");
        };
        let (inner, outer) = (inner_radius * 50.0, outer_radius * 50.0);
        let fill = linear_rgb(*color);
        let sector = sweep_angle / 2.0 * (outer * outer - inner * inner);
        assert_shape(&frame, shape, fill, sector, what);

        let [x, y, ..] = shape.rect;
        let at = |degrees: f32| {
            let (radius, angle) = ((inner + outer) / 2.0, degrees.to_radians());
            (
                x + 50.0 + radius * angle.sin(),
                y + 50.0 - radius * angle.cos(),
            )
        };
        assert_pixels_store(&frame, &[at(*drawn)], fill, &format!("{what} at {drawn}°"));
        if let Some(open) = *open {
            assert_pixels_store(&frame, &[at(open)], WHITE, &format!("{what} at {open}°"));
        }
    }

    // Round-capped arc: covers the annular sector plus two semicircular caps
    // (one full circle of radius half_thickness), so a point just past the
    // nominal endpoint along the centerline is inside while the gap stays clear.
    let rounded = Placed::new(
        Shape::arc(0.0, 0.75 * TAU, 0.7, 1.0).cap(CapStyle::Round),
        [50.0, 30.0, 100.0, 100.0],
    );
    let color = Color::rgb(10, 116, 230);
    let fill = linear_rgb(color);
    let frame = draw(scene, [(&rounded, color)]);
    let (inner, outer) = (35.0_f32, 50.0_f32);
    let half_t = (outer - inner) / 2.0;
    let expected_area = (0.75 * TAU) / 2.0 * (outer * outer - inner * inner) + PI * half_t * half_t;
    assert_shape(
        &frame,
        &rounded,
        fill,
        expected_area,
        "round-capped 75% arc",
    );

    let mid_r = (inner + outer) / 2.0;
    let at_round = |degrees: f32| {
        let angle = degrees.to_radians();
        (100.0 + mid_r * angle.sin(), 80.0 - mid_r * angle.cos())
    };
    // Endpoint (270°) and 4° into the cap (274°, well inside asin(7.5/42.5) ≈ 10.2°)
    // are solidly filled; midpoint of the gap (315°) stays white.
    assert_pixels_store(&frame, &[at_round(270.0)], fill, "round cap at endpoint");
    assert_pixels_store(&frame, &[at_round(274.0)], fill, "round cap past endpoint");
    assert_pixels_store(&frame, &[at_round(315.0)], WHITE, "round cap gap");
}
