//! Golden image tests for shape primitives.
//!
//! These tests verify the SDF rendering of non-rectangle shapes including:
//! - Ellipses (circles, ovals)
//! - Triangles (all four directions)
//! - Hexagons, octagons, stars
//! - Lines (horizontal, vertical, diagonal)
//! - Callouts (tooltip shapes)
//! - Arcs (progress rings, pie slices, semicircles)

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::testing::CompositorTestHarness;
use lumina::{CLASSIC_STAR_RATIO, CalloutConfig, Edge, Shape, TriangleDirection};

/// Test rendering ellipse shapes (circles and ovals)
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_ellipse() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let quads = [
        // Circle (equal width/height)
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::srgb(0.3, 0.6, 0.9))
            .with_shape_type(1), // Ellipse
        // Horizontal oval
        QuadInstance::new()
            .at(200.0, 50.0)
            .size(150.0, 80.0)
            .color(Color::srgb(0.9, 0.4, 0.3))
            .with_shape_type(1),
        // Vertical oval
        QuadInstance::new()
            .at(100.0, 180.0)
            .size(80.0, 100.0)
            .color(Color::srgb(0.4, 0.8, 0.4))
            .with_shape_type(1),
    ];

    let result = harness
        .render_and_compare("shapes/ellipse", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering triangles in all four directions
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_triangles() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(500, 300)).expect("Failed to create harness");

    let directions = [
        (TriangleDirection::Up, Color::srgb(0.9, 0.3, 0.3)),
        (TriangleDirection::Down, Color::srgb(0.3, 0.9, 0.3)),
        (TriangleDirection::Left, Color::srgb(0.3, 0.3, 0.9)),
        (TriangleDirection::Right, Color::srgb(0.9, 0.9, 0.3)),
    ];

    let mut quads = Vec::new();
    for (i, (dir, color)) in directions.iter().enumerate() {
        let shape = Shape::triangle(*dir);
        let polygon_id = harness
            .compositor_mut()
            .polygons_mut()
            .expect("No polygon buffer")
            .add_shape(&shape);

        quads.push(
            QuadInstance::new()
                .at(30.0 + (i as f32 * 120.0), 100.0)
                .size(80.0, 80.0)
                .color(*color)
                .with_shape_type(2) // Polygon
                .with_polygon(polygon_id)
                .with_vertex_count(3),
        );
    }

    let result = harness
        .render_and_compare("shapes/triangles", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering regular polygons: hexagon, octagon, diamond
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_polygons() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(500, 200)).expect("Failed to create harness");

    let shapes = [
        (Shape::hexagon(), Color::srgb(0.4, 0.7, 0.3), 6u8),
        (Shape::octagon(), Color::srgb(0.7, 0.3, 0.5), 8u8),
        (Shape::diamond(), Color::srgb(0.3, 0.5, 0.8), 4u8),
    ];

    let mut quads = Vec::new();
    for (i, (shape, color, vertex_count)) in shapes.iter().enumerate() {
        let polygon_id = harness
            .compositor_mut()
            .polygons_mut()
            .expect("No polygon buffer")
            .add_shape(shape);

        quads.push(
            QuadInstance::new()
                .at(50.0 + (i as f32 * 150.0), 50.0)
                .size(100.0, 100.0)
                .color(*color)
                .with_shape_type(2)
                .with_polygon(polygon_id)
                .with_vertex_count(*vertex_count),
        );
    }

    let result = harness
        .render_and_compare("shapes/polygons", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering star shapes
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_stars() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(500, 200)).expect("Failed to create harness");

    let shapes = [
        (
            Shape::star(5, CLASSIC_STAR_RATIO),
            Color::srgb(0.95, 0.8, 0.2),
            10u8,
        ),
        (Shape::star(6, 0.5), Color::srgb(0.9, 0.5, 0.2), 12u8),
        (Shape::star(4, 0.4), Color::srgb(0.8, 0.3, 0.6), 8u8),
    ];

    let mut quads = Vec::new();
    for (i, (shape, color, vertex_count)) in shapes.iter().enumerate() {
        let polygon_id = harness
            .compositor_mut()
            .polygons_mut()
            .expect("No polygon buffer")
            .add_shape(shape);

        quads.push(
            QuadInstance::new()
                .at(50.0 + (i as f32 * 150.0), 50.0)
                .size(100.0, 100.0)
                .color(*color)
                .with_shape_type(2)
                .with_polygon(polygon_id)
                .with_vertex_count(*vertex_count),
        );
    }

    let result = harness
        .render_and_compare("shapes/stars", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering line shapes (horizontal, vertical, diagonal)
///
/// Line thickness is now specified via `.thickness()` in logical pixels,
/// decoupled from element bounds. This enables thin diagonal lines that
/// were previously impossible when thickness was tied to element height.
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_lines() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // Thickness specified via .thickness() - element size is just the "canvas"
    let shapes = [
        // 4px thick horizontal line
        (
            Shape::line_horizontal().thickness(4.0),
            50.0,
            30.0,
            200.0,
            20.0,
            Color::srgb(0.5, 0.5, 0.6),
        ),
        // 4px thick vertical line
        (
            Shape::line_vertical().thickness(4.0),
            300.0,
            30.0,
            20.0,
            150.0,
            Color::srgb(0.4, 0.7, 0.4),
        ),
        // 4px thick diagonal - now possible! (was impossible when thickness = element height)
        (
            Shape::line_diagonal_down().thickness(4.0),
            50.0,
            100.0,
            120.0,
            120.0,
            Color::srgb(0.7, 0.4, 0.5),
        ),
        // 4px thick diagonal up
        (
            Shape::line_diagonal_up().thickness(4.0),
            200.0,
            100.0,
            120.0,
            120.0,
            Color::srgb(0.5, 0.4, 0.7),
        ),
    ];

    let mut quads = Vec::new();
    for (shape, x, y, w, h, color) in shapes.iter() {
        let polygon_id = harness
            .compositor_mut()
            .polygons_mut()
            .expect("No polygon buffer")
            .add_shape(shape);

        quads.push(
            QuadInstance::new()
                .at(*x, *y)
                .size(*w, *h)
                .color(*color)
                .with_shape_type(3) // Line
                .with_polygon(polygon_id)
                .with_vertex_count(2),
        );
    }

    let result = harness
        .render_and_compare("shapes/lines", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering callout shapes (tooltip pointers on each edge)
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_callouts() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(600, 400)).expect("Failed to create harness");

    let edges = [
        (Edge::Top, 50.0, 50.0),
        (Edge::Bottom, 200.0, 50.0),
        (Edge::Left, 350.0, 50.0),
        (Edge::Right, 50.0, 220.0),
    ];

    let colors = [
        Color::srgb(0.2, 0.2, 0.25),
        Color::srgb(0.15, 0.25, 0.35),
        Color::srgb(0.25, 0.2, 0.3),
        Color::srgb(0.3, 0.25, 0.2),
    ];

    let (w, h) = (130.0, 100.0);
    let mut quads = Vec::new();
    for (i, (edge, x, y)) in edges.iter().enumerate() {
        let shape = CalloutConfig::new(*edge)
            .position(0.5)
            .pointer_size(15.0, 10.0)
            .build(w, h);

        let vertex_count = match &shape {
            Shape::Polygon { count, .. } => *count,
            _ => 7,
        };

        let polygon_id = harness
            .compositor_mut()
            .polygons_mut()
            .expect("No polygon buffer")
            .add_shape(&shape);

        quads.push(
            QuadInstance::new()
                .at(*x, *y)
                .size(w, h)
                .color(colors[i])
                .with_shape_type(2) // Polygon
                .with_polygon(polygon_id)
                .with_vertex_count(vertex_count),
        );
    }

    let result = harness
        .render_and_compare("shapes/callouts", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test callouts with visible rounded corners and aspect-ratio-independent pointers.
///
/// Uses `build(w, h)` so the pointer shape is consistent across all
/// edges. All callouts use the same element size for direct visual comparison.
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_callouts_rounded() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(600, 300)).expect("Failed to create harness");

    // All callouts use the same element size so pointer proportions
    // are directly comparable across edges.
    let configs = [
        // (edge, position, corner_radius_px, x, y, w, h)
        (Edge::Bottom, 0.5, 8.0, 30.0, 30.0, 150.0, 100.0),
        (Edge::Top, 0.5, 8.0, 210.0, 40.0, 150.0, 100.0),
        (Edge::Bottom, 0.3, 6.0, 390.0, 30.0, 150.0, 100.0),
        (Edge::Left, 0.5, 8.0, 30.0, 170.0, 150.0, 100.0),
        (Edge::Right, 0.5, 8.0, 210.0, 170.0, 150.0, 100.0),
    ];

    let colors = [
        Color::srgb(0.2, 0.5, 0.8),
        Color::srgb(0.8, 0.3, 0.4),
        Color::srgb(0.3, 0.7, 0.4),
        Color::srgb(0.6, 0.4, 0.8),
        Color::srgb(0.8, 0.6, 0.2),
    ];

    let mut quads = Vec::new();
    for (i, (edge, pos, cr, x, y, w, h)) in configs.iter().enumerate() {
        let shape = CalloutConfig::new(*edge)
            .position(*pos)
            .pointer_size(10.0, 12.0)
            .corner_radius(*cr)
            .build(*w, *h);

        let vertex_count = match &shape {
            Shape::Polygon { count, .. } => *count,
            _ => 7,
        };

        let polygon_id = harness
            .compositor_mut()
            .polygons_mut()
            .expect("No polygon buffer")
            .add_shape(&shape);

        quads.push(
            QuadInstance::new()
                .at(*x, *y)
                .size(*w, *h)
                .color(colors[i])
                .with_shape_type(2) // Polygon
                .with_polygon(polygon_id)
                .with_vertex_count(vertex_count),
        );
    }

    let result = harness
        .render_and_compare("shapes/callouts_rounded", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering chevron and arrow shapes
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_arrows() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(500, 200)).expect("Failed to create harness");

    let shapes = [
        (
            Shape::chevron(TriangleDirection::Right, 0.4),
            Color::srgb(0.3, 0.7, 0.9),
        ),
        (
            Shape::arrow(TriangleDirection::Right, 0.5),
            Color::srgb(0.9, 0.6, 0.2),
        ),
        (
            Shape::chevron(TriangleDirection::Down, 0.3),
            Color::srgb(0.6, 0.3, 0.8),
        ),
    ];

    let mut quads = Vec::new();
    for (i, (shape, color)) in shapes.iter().enumerate() {
        let vertex_count = match shape {
            Shape::Polygon { count, .. } => *count,
            _ => 6,
        };

        let polygon_id = harness
            .compositor_mut()
            .polygons_mut()
            .expect("No polygon buffer")
            .add_shape(shape);

        quads.push(
            QuadInstance::new()
                .at(50.0 + (i as f32 * 150.0), 50.0)
                .size(100.0, 100.0)
                .color(*color)
                .with_shape_type(2)
                .with_polygon(polygon_id)
                .with_vertex_count(vertex_count),
        );
    }

    let result = harness
        .render_and_compare("shapes/arrows", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering polylines (connected multi-segment paths)
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_polylines() {
    use lumina::JoinStyle;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(500, 300)).expect("Failed to create harness");

    let mut quads = Vec::new();

    // Simple 3-segment connector (step pattern)
    let step_path = Shape::polyline(
        &[(0.0, 0.5), (0.3, 0.5), (0.3, 0.0), (1.0, 0.0)],
        0.08, // 8% width
        JoinStyle::Miter,
    )
    .expect("Valid polyline");

    let step_id = harness
        .compositor_mut()
        .polygons_mut()
        .expect("No polygon buffer")
        .add_shape(&step_path);

    quads.push(
        QuadInstance::new()
            .at(30.0, 30.0)
            .size(150.0, 80.0)
            .color(Color::srgb(0.4, 0.7, 0.9))
            .with_shape_type(2) // Polygon (polylines render as filled polygons)
            .with_polygon(step_id)
            .with_vertex_count(step_path.vertex_count() as u8),
    );

    // Zigzag pattern
    let zigzag = Shape::polyline(
        &[(0.0, 1.0), (0.25, 0.0), (0.5, 1.0), (0.75, 0.0), (1.0, 1.0)],
        0.06,
        JoinStyle::Miter,
    )
    .expect("Valid polyline");

    let zigzag_id = harness
        .compositor_mut()
        .polygons_mut()
        .expect("No polygon buffer")
        .add_shape(&zigzag);

    quads.push(
        QuadInstance::new()
            .at(220.0, 30.0)
            .size(200.0, 80.0)
            .color(Color::srgb(0.9, 0.5, 0.3))
            .with_shape_type(2)
            .with_polygon(zigzag_id)
            .with_vertex_count(zigzag.vertex_count() as u8),
    );

    // L-shaped connector
    let l_shape = Shape::polyline(&[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0)], 0.1, JoinStyle::Miter)
        .expect("Valid polyline");

    let l_id = harness
        .compositor_mut()
        .polygons_mut()
        .expect("No polygon buffer")
        .add_shape(&l_shape);

    quads.push(
        QuadInstance::new()
            .at(30.0, 150.0)
            .size(100.0, 100.0)
            .color(Color::srgb(0.5, 0.8, 0.4))
            .with_shape_type(2)
            .with_polygon(l_id)
            .with_vertex_count(l_shape.vertex_count() as u8),
    );

    // U-shaped path
    let u_shape = Shape::polyline(
        &[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)],
        0.08,
        JoinStyle::Miter,
    )
    .expect("Valid polyline");

    let u_id = harness
        .compositor_mut()
        .polygons_mut()
        .expect("No polygon buffer")
        .add_shape(&u_shape);

    quads.push(
        QuadInstance::new()
            .at(170.0, 150.0)
            .size(120.0, 100.0)
            .color(Color::srgb(0.7, 0.4, 0.8))
            .with_shape_type(2)
            .with_polygon(u_id)
            .with_vertex_count(u_shape.vertex_count() as u8),
    );

    // Arrow-like path (for flow diagrams)
    let arrow_path = Shape::polyline(
        &[
            (0.0, 0.5),
            (0.7, 0.5),
            (0.7, 0.0),
            (1.0, 0.5),
            (0.7, 1.0),
            (0.7, 0.5),
        ],
        0.05,
        JoinStyle::Miter,
    )
    .expect("Valid polyline");

    let arrow_id = harness
        .compositor_mut()
        .polygons_mut()
        .expect("No polygon buffer")
        .add_shape(&arrow_path);

    quads.push(
        QuadInstance::new()
            .at(330.0, 150.0)
            .size(140.0, 100.0)
            .color(Color::srgb(0.9, 0.7, 0.2))
            .with_shape_type(2)
            .with_polygon(arrow_id)
            .with_vertex_count(arrow_path.vertex_count() as u8),
    );

    let result = harness
        .render_and_compare("shapes/polylines", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test mixed shapes rendered together (realistic UI scenario)
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_mixed() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(600, 400)).expect("Failed to create harness");

    let mut quads = Vec::new();

    // RoundedRect background
    quads.push(
        QuadInstance::new()
            .at(20.0, 20.0)
            .size(560.0, 360.0)
            .color(Color::srgb(0.15, 0.15, 0.18))
            .corner_radii([12.0, 12.0, 12.0, 12.0]),
    );

    // Ellipse (avatar placeholder)
    quads.push(
        QuadInstance::new()
            .at(40.0, 40.0)
            .size(60.0, 60.0)
            .color(Color::srgb(0.4, 0.6, 0.9))
            .with_shape_type(1),
    );

    // Triangle (dropdown indicator)
    let tri_shape = Shape::triangle(TriangleDirection::Down);
    let tri_id = harness
        .compositor_mut()
        .polygons_mut()
        .expect("No polygon buffer")
        .add_shape(&tri_shape);
    quads.push(
        QuadInstance::new()
            .at(520.0, 55.0)
            .size(30.0, 20.0)
            .color(Color::srgb(0.6, 0.6, 0.7))
            .with_shape_type(2)
            .with_polygon(tri_id)
            .with_vertex_count(3),
    );

    // Hexagon (decorative)
    let hex_shape = Shape::hexagon();
    let hex_id = harness
        .compositor_mut()
        .polygons_mut()
        .expect("No polygon buffer")
        .add_shape(&hex_shape);
    quads.push(
        QuadInstance::new()
            .at(480.0, 150.0)
            .size(80.0, 80.0)
            .color(Color::srgb(0.3, 0.7, 0.5))
            .with_shape_type(2)
            .with_polygon(hex_id)
            .with_vertex_count(6),
    );

    // Star (rating) - reuse same polygon for all stars
    let star_shape = Shape::star(5, CLASSIC_STAR_RATIO);
    let star_id = harness
        .compositor_mut()
        .polygons_mut()
        .expect("No polygon buffer")
        .add_shape(&star_shape);
    for i in 0..3 {
        quads.push(
            QuadInstance::new()
                .at(40.0 + (i as f32 * 45.0), 300.0)
                .size(40.0, 40.0)
                .color(Color::srgb(0.95, 0.8, 0.2))
                .with_shape_type(2)
                .with_polygon(star_id)
                .with_vertex_count(10),
        );
    }

    // Line separator - using explicit thickness (2px line)
    let line_shape = Shape::line_horizontal().thickness(2.0);
    let line_id = harness
        .compositor_mut()
        .polygons_mut()
        .expect("No polygon buffer")
        .add_shape(&line_shape);
    quads.push(
        QuadInstance::new()
            .at(40.0, 130.0)
            .size(520.0, 10.0) // Height is now just the canvas, not the line thickness
            .color(Color::srgb(0.3, 0.3, 0.35))
            .with_shape_type(3)
            .with_polygon(line_id)
            .with_vertex_count(2),
    );

    let result = harness
        .render_and_compare(
            "shapes/mixed",
            &quads,
            wgpu::Color {
                r: 0.1,
                g: 0.1,
                b: 0.12,
                a: 1.0,
            },
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering arc shapes (progress rings, pie slices, semicircles)
#[test]
#[ignore = "requires GPU backend"]
fn golden_shape_arcs() {
    use std::f32::consts::TAU;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(600, 400)).expect("Failed to create harness");

    let arcs = [
        // 75% progress ring (thick ring, 3/4 sweep)
        (
            Shape::progress_ring(0.75),
            50.0,
            30.0,
            100.0,
            100.0,
            Color::srgb(0.3, 0.7, 0.9),
        ),
        // Full ring (complete circle with hole)
        (
            Shape::arc(0.0, TAU, 0.8, 1.0),
            180.0,
            30.0,
            100.0,
            100.0,
            Color::srgb(0.9, 0.5, 0.3),
        ),
        // Pie slice (quarter, no hole)
        (
            Shape::pie_slice(0.0, TAU / 4.0),
            310.0,
            30.0,
            100.0,
            100.0,
            Color::srgb(0.5, 0.8, 0.4),
        ),
        // Semicircle (flat edge at bottom)
        (
            Shape::semicircle(TriangleDirection::Down),
            440.0,
            30.0,
            100.0,
            100.0,
            Color::srgb(0.8, 0.4, 0.7),
        ),
        // Thin gauge arc (270° sweep, thin ring)
        (
            Shape::arc(-TAU * 3.0 / 8.0, TAU * 3.0 / 4.0, 0.85, 1.0),
            50.0,
            170.0,
            100.0,
            100.0,
            Color::srgb(0.6, 0.6, 0.9),
        ),
        // Half ring (donut half)
        (
            Shape::arc(0.0, std::f32::consts::PI, 0.6, 1.0),
            180.0,
            170.0,
            100.0,
            100.0,
            Color::srgb(0.9, 0.8, 0.3),
        ),
        // Small sweep (30° wedge)
        (
            Shape::arc(0.0, TAU / 12.0, 0.0, 1.0),
            310.0,
            170.0,
            100.0,
            100.0,
            Color::srgb(0.4, 0.9, 0.7),
        ),
        // Nearly full ring with small gap
        (
            Shape::arc(0.0, TAU * 0.9, 0.7, 1.0),
            440.0,
            170.0,
            100.0,
            100.0,
            Color::srgb(0.9, 0.4, 0.4),
        ),
    ];

    let mut quads = Vec::new();
    for (shape, x, y, w, h, color) in arcs.iter() {
        let polygon_id = harness
            .compositor_mut()
            .polygons_mut()
            .expect("No polygon buffer")
            .add_shape(shape);

        quads.push(
            QuadInstance::new()
                .at(*x, *y)
                .size(*w, *h)
                .color(*color)
                .with_shape_type(4) // Arc
                .with_polygon(polygon_id),
        );
    }

    let result = harness
        .render_and_compare("shapes/arcs", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
