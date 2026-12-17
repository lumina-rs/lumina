//! Shape primitives demo - showcasing triangles, ellipses, hexagons, stars, callouts, lines, polylines, arcs, and high-vertex polygons.
//!
//! This example demonstrates Lumina's SDF shape rendering capabilities beyond rounded rectangles:
//!
//! - **Triangles**: Dropdown indicators, play buttons, directional arrows
//! - **Ellipses**: Avatars, progress rings, status indicators
//! - **Hexagons**: Modular synth layouts, creative game UI
//! - **Stars**: Rating displays, decorative elements
//! - **Callouts**: Tooltips, speech bubbles
//! - **Lines**: Separators, connectors
//! - **Polylines**: Multi-segment connectors, flowchart paths
//! - **Arcs**: Progress rings, pie slices, gauges, spinners
//! - **High-vertex polygons**: 24-gons, 12-pointed stars, dodecagons (requires 24-vertex limit)
//! - **Gradient borders**: the stroke annulus painted from a conic or linear gradient
//!
//! All shapes support the same effects as rectangles: shadows, borders, rotation, skew.
//!
//! Controls:
//! - Q/Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::backend::gradients::GradientDefinition;
use lumina::{
    CalloutConfig, Edge, Gradient, JoinStyle, Quad, Radius, Shape, StrokePattern, Style,
    TriangleDirection,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const ROW_Y: [f32; 8] = [54.0, 156.0, 254.0, 352.0, 444.0, 536.0, 640.0, 746.0];

#[cfg(feature = "text")]
const ROW_LABELS: [&str; 8] = [
    "1. Basic Shapes — RoundedRect, Ellipse, Triangle, Hexagon, Star, Octagon",
    "2. Triangles & Transforms — 4 Directions, Rotating Hexagon, Pulsing Star, Diamond",
    "3. Callouts — Tooltip pointers on Top, Bottom, Left, Right edges",
    "4. Lines & Arrows — Solid, Dashed, Dotted, Vertical, Diagonal, Chevron, Arrow",
    "5. Polylines — Step, Zigzag, L-shape, U-shape, S-curve",
    "6. Arcs — Progress Ring, Spinner, Pie Chart, Donut, Gauge, Semicircle",
    "7. High-Vertex Polygons — 24-gon, Dodecagon, 12-Star, 8-Star, Rotating 12-Star, 18-gon",
    "8. Gradient Borders — Spinning Conic Rainbows, Linear, Tinted Solid",
];

fn create_shapes(width: f32, height: f32, time: f64) -> Vec<Quad> {
    let mut quads = Vec::new();

    // Dark background
    quads.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(width, height)
            .color(Color::srgba(0.05, 0.05, 0.08, 1.0)),
    );

    let [
        row_1_y,
        row_2_y,
        row_3_y,
        row_4_y,
        row_5_y,
        row_6_y,
        row_7_y,
        row_8_y,
    ] = ROW_Y;

    // =========================================================================
    // Row 1: Basic shapes - RoundedRect, Ellipse, Triangle, Hexagon, Star
    // =========================================================================

    // RoundedRect (default shape - for comparison)
    quads.push(
        Quad::new()
            .at(50.0, row_1_y)
            .size(92.0, 68.0)
            .color(Color::srgba(0.3, 0.5, 0.9, 1.0))
            .corner_radius(12.0)
            .shadow(8.0, Color::srgba(0.0, 0.0, 0.2, 0.4), [2.0, 4.0]),
    );

    // Ellipse
    quads.push(
        Quad::new().at(175.0, row_1_y).size(92.0, 68.0).with_style(
            Style::new()
                .shape(Shape::Ellipse)
                .background(Color::srgba(0.5, 0.3, 0.8, 1.0))
                .shadow(8.0, Color::srgba(0.2, 0.0, 0.3, 0.4), [2.0, 4.0]),
        ),
    );

    // Triangle (down - dropdown indicator)
    quads.push(
        Quad::new().at(300.0, row_1_y).size(72.0, 64.0).with_style(
            Style::new()
                .shape(Shape::triangle(TriangleDirection::Down))
                .background(Color::srgba(0.9, 0.4, 0.3, 1.0))
                .shadow(8.0, Color::srgba(0.3, 0.0, 0.0, 0.4), [2.0, 4.0]),
        ),
    );

    // Hexagon
    quads.push(
        Quad::new().at(408.0, row_1_y).size(78.0, 68.0).with_style(
            Style::new()
                .shape(Shape::hexagon())
                .background(Color::srgba(0.3, 0.8, 0.5, 1.0))
                .shadow(8.0, Color::srgba(0.0, 0.3, 0.1, 0.4), [2.0, 4.0]),
        ),
    );

    // Star (5-pointed)
    quads.push(
        Quad::new().at(522.0, row_1_y).size(74.0, 74.0).with_style(
            Style::new()
                .shape(Shape::star(5, lumina::CLASSIC_STAR_RATIO))
                .background(Color::srgba(0.95, 0.8, 0.2, 1.0))
                .shadow(10.0, Color::srgba(0.4, 0.3, 0.0, 0.4), [2.0, 4.0]),
        ),
    );

    // Octagon
    quads.push(
        Quad::new().at(636.0, row_1_y).size(70.0, 70.0).with_style(
            Style::new()
                .shape(Shape::octagon())
                .background(Color::srgba(0.8, 0.3, 0.5, 1.0))
                .shadow(8.0, Color::srgba(0.3, 0.0, 0.1, 0.4), [2.0, 4.0]),
        ),
    );

    // =========================================================================
    // Row 2: Triangle directions + animated rotation
    // =========================================================================

    let directions = [
        TriangleDirection::Up,
        TriangleDirection::Down,
        TriangleDirection::Left,
        TriangleDirection::Right,
    ];
    let dir_colors = [
        Color::srgba(0.9, 0.3, 0.3, 1.0),
        Color::srgba(0.3, 0.9, 0.3, 1.0),
        Color::srgba(0.3, 0.3, 0.9, 1.0),
        Color::srgba(0.9, 0.9, 0.3, 1.0),
    ];
    for (i, (dir, color)) in directions.iter().zip(dir_colors.iter()).enumerate() {
        quads.push(
            Quad::new()
                .at(50.0 + (i as f32 * 85.0), row_2_y)
                .size(60.0, 60.0)
                .with_style(
                    Style::new()
                        .shape(Shape::triangle(*dir))
                        .background(*color)
                        .border(2.0, Color::WHITE.with_alpha(0.5)),
                ),
        );
    }

    // Rotating hexagon
    let rotation_deg = (time * 45.0).rem_euclid(360.0) as f32;
    quads.push(
        Quad::new().at(410.0, row_2_y).size(66.0, 66.0).with_style(
            Style::new()
                .shape(Shape::hexagon())
                .background(Color::srgba(0.4, 0.7, 0.9, 1.0))
                .rotate_degrees(rotation_deg)
                .transform_origin(0.5, 0.5),
        ),
    );

    // Pulsing star
    let scale = 1.0 + (time * 2.0).sin() as f32 * 0.15;
    quads.push(
        Quad::new()
            .at(520.0, row_2_y)
            .size(62.0 * scale, 62.0 * scale)
            .with_style(
                Style::new()
                    .shape(Shape::star(6, 0.5))
                    .background(Color::srgba(0.9, 0.5, 0.2, 1.0))
                    .shadow(12.0, Color::srgba(0.4, 0.2, 0.0, 0.5), [0.0, 4.0]),
            ),
    );

    // Diamond
    quads.push(
        Quad::new().at(640.0, row_2_y).size(58.0, 70.0).with_style(
            Style::new()
                .shape(Shape::diamond())
                .background(Color::srgba(0.6, 0.3, 0.8, 1.0))
                .border(2.0, Color::srgba(0.8, 0.6, 1.0, 0.8)),
        ),
    );

    // =========================================================================
    // Row 3: Callouts (tooltip shapes)
    // =========================================================================

    let callout_colors = [
        Color::srgba(0.2, 0.2, 0.25, 0.95),
        Color::srgba(0.15, 0.25, 0.35, 0.95),
        Color::srgba(0.25, 0.2, 0.3, 0.95),
        Color::srgba(0.3, 0.25, 0.2, 0.95),
    ];
    let edges = [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right];

    for (i, (edge, color)) in edges.iter().zip(callout_colors.iter()).enumerate() {
        let callout = CalloutConfig::new(*edge)
            .position(0.3 + (i as f32 * 0.15))
            .pointer_size(12.0, 9.0)
            .build(150.0, 70.0);
        quads.push(
            Quad::new()
                .at(50.0 + (i as f32 * 170.0), row_3_y)
                .size(150.0, 70.0)
                .with_style(
                    Style::new()
                        .shape(callout)
                        .background(*color)
                        .border(1.0, Color::WHITE.with_alpha(0.2))
                        .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 6.0]),
                ),
        );
    }

    // =========================================================================
    // Row 4: Lines with different styles
    // =========================================================================

    // Solid horizontal line
    quads.push(
        Quad::new()
            .at(50.0, row_4_y + 4.0)
            .size(150.0, 3.0)
            .with_style(
                Style::new()
                    .shape(Shape::line_horizontal())
                    .background(Color::srgba(0.6, 0.6, 0.7, 1.0)),
            ),
    );

    // Dashed line
    quads.push(
        Quad::new()
            .at(50.0, row_4_y + 28.0)
            .size(150.0, 3.0)
            .with_style(
                Style::new()
                    .shape(Shape::line_horizontal())
                    .stroke_pattern(StrokePattern::dashed(12.0, 6.0))
                    .background(Color::srgba(0.4, 0.7, 0.9, 1.0)),
            ),
    );

    // Dotted line
    quads.push(
        Quad::new()
            .at(50.0, row_4_y + 52.0)
            .size(150.0, 3.0)
            .with_style(
                Style::new()
                    .shape(Shape::line_horizontal())
                    .stroke_pattern(StrokePattern::dotted(4.0))
                    .background(Color::srgba(0.9, 0.5, 0.3, 1.0)),
            ),
    );

    // Vertical line
    quads.push(
        Quad::new().at(240.0, row_4_y).size(3.0, 64.0).with_style(
            Style::new()
                .shape(Shape::line_vertical())
                .background(Color::srgba(0.5, 0.8, 0.4, 1.0)),
        ),
    );

    // Diagonal lines
    quads.push(
        Quad::new().at(280.0, row_4_y).size(90.0, 64.0).with_style(
            Style::new()
                .shape(Shape::line_diagonal_down())
                .background(Color::srgba(0.8, 0.4, 0.6, 1.0)),
        ),
    );

    quads.push(
        Quad::new().at(395.0, row_4_y).size(90.0, 64.0).with_style(
            Style::new()
                .shape(Shape::line_diagonal_up())
                .background(Color::srgba(0.6, 0.4, 0.8, 1.0)),
        ),
    );

    // Chevron (arrow shape)
    quads.push(
        Quad::new().at(520.0, row_4_y).size(52.0, 64.0).with_style(
            Style::new()
                .shape(Shape::chevron(TriangleDirection::Right, 0.4))
                .background(Color::srgba(0.3, 0.7, 0.9, 1.0))
                .shadow(6.0, Color::srgba(0.0, 0.2, 0.3, 0.4), [2.0, 3.0]),
        ),
    );

    // Arrow
    quads.push(
        Quad::new()
            .at(610.0, row_4_y + 6.0)
            .size(96.0, 52.0)
            .with_style(
                Style::new()
                    .shape(Shape::arrow(TriangleDirection::Right, 0.5))
                    .background(Color::srgba(0.9, 0.6, 0.2, 1.0))
                    .shadow(8.0, Color::srgba(0.3, 0.2, 0.0, 0.4), [2.0, 4.0]),
            ),
    );

    // =========================================================================
    // Row 5: Polylines (multi-segment connectors)
    // =========================================================================

    // Step connector (typical flowchart pattern)
    if let Ok(step_path) = Shape::polyline(
        &[(0.0, 0.5), (0.4, 0.5), (0.4, 0.0), (1.0, 0.0)],
        0.06,
        JoinStyle::Miter,
    ) {
        quads.push(
            Quad::new().at(50.0, row_5_y).size(135.0, 64.0).with_style(
                Style::new()
                    .shape(step_path)
                    .background(Color::srgba(0.4, 0.7, 0.9, 1.0))
                    .shadow(4.0, Color::srgba(0.0, 0.2, 0.3, 0.3), [1.0, 2.0]),
            ),
        );
    }

    // Zigzag connector
    if let Ok(zigzag) = Shape::polyline(
        &[(0.0, 0.8), (0.33, 0.2), (0.66, 0.8), (1.0, 0.2)],
        0.05,
        JoinStyle::Miter,
    ) {
        quads.push(
            Quad::new().at(215.0, row_5_y).size(145.0, 64.0).with_style(
                Style::new()
                    .shape(zigzag)
                    .background(Color::srgba(0.9, 0.5, 0.3, 1.0))
                    .shadow(4.0, Color::srgba(0.3, 0.1, 0.0, 0.3), [1.0, 2.0]),
            ),
        );
    }

    // L-shaped connector
    if let Ok(l_shape) = Shape::polyline(
        &[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0)],
        0.08,
        JoinStyle::Miter,
    ) {
        quads.push(
            Quad::new().at(390.0, row_5_y).size(85.0, 64.0).with_style(
                Style::new()
                    .shape(l_shape)
                    .background(Color::srgba(0.5, 0.8, 0.4, 1.0))
                    .shadow(4.0, Color::srgba(0.1, 0.3, 0.0, 0.3), [1.0, 2.0]),
            ),
        );
    }

    // U-shaped path
    if let Ok(u_shape) = Shape::polyline(
        &[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)],
        0.07,
        JoinStyle::Miter,
    ) {
        quads.push(
            Quad::new().at(505.0, row_5_y).size(95.0, 64.0).with_style(
                Style::new()
                    .shape(u_shape)
                    .background(Color::srgba(0.7, 0.4, 0.8, 1.0))
                    .shadow(4.0, Color::srgba(0.2, 0.0, 0.3, 0.3), [1.0, 2.0]),
            ),
        );
    }

    // S-curve connector
    if let Ok(s_curve) = Shape::polyline(
        &[
            (0.0, 0.0),
            (0.3, 0.0),
            (0.3, 1.0),
            (0.7, 1.0),
            (0.7, 0.0),
            (1.0, 0.0),
        ],
        0.05,
        JoinStyle::Miter,
    ) {
        quads.push(
            Quad::new().at(630.0, row_5_y).size(120.0, 64.0).with_style(
                Style::new()
                    .shape(s_curve)
                    .background(Color::srgba(0.95, 0.8, 0.2, 1.0))
                    .shadow(4.0, Color::srgba(0.3, 0.2, 0.0, 0.3), [1.0, 2.0]),
            ),
        );
    }

    // =========================================================================
    // Row 6: Arc shapes (progress rings, spinners, pie slices, gauges)
    // =========================================================================

    {
        use std::f32::consts::TAU;

        // Animated progress ring (fills over time)
        let progress = (time * 0.3).fract() as f32;
        quads.push(
            Quad::new().at(50.0, row_6_y).size(76.0, 76.0).with_style(
                Style::new()
                    .shape(Shape::progress_ring(progress))
                    .background(Color::srgba(0.3, 0.7, 0.95, 1.0))
                    .shadow(6.0, Color::srgba(0.0, 0.3, 0.6, 0.3), [2.0, 3.0]),
            ),
        );

        // Animated spinner (rotating arc with gap)
        let spin_start = (time * 3.0).rem_euclid(std::f64::consts::TAU) as f32;
        quads.push(
            Quad::new().at(168.0, row_6_y).size(76.0, 76.0).with_style(
                Style::new()
                    .shape(Shape::arc(spin_start, TAU * 0.7, 0.8, 1.0))
                    .background(Color::srgba(0.9, 0.5, 0.3, 1.0)),
            ),
        );

        // Pie chart (three slices)
        let slices = [
            (0.0, TAU * 0.4, Color::srgba(0.4, 0.8, 0.5, 1.0)),
            (TAU * 0.4, TAU * 0.35, Color::srgba(0.5, 0.6, 0.95, 1.0)),
            (TAU * 0.75, TAU * 0.25, Color::srgba(0.95, 0.7, 0.3, 1.0)),
        ];
        for (start, sweep, color) in slices {
            quads.push(
                Quad::new().at(286.0, row_6_y).size(76.0, 76.0).with_style(
                    Style::new()
                        .shape(Shape::pie_slice(start, sweep))
                        .background(color),
                ),
            );
        }

        // Donut chart (three segments with hole)
        let donut_slices = [
            (0.0, TAU * 0.5, Color::srgba(0.8, 0.4, 0.7, 1.0)),
            (TAU * 0.5, TAU * 0.3, Color::srgba(0.4, 0.8, 0.8, 1.0)),
            (TAU * 0.8, TAU * 0.2, Color::srgba(0.95, 0.85, 0.3, 1.0)),
        ];
        for (start, sweep, color) in donut_slices {
            quads.push(
                Quad::new().at(404.0, row_6_y).size(76.0, 76.0).with_style(
                    Style::new()
                        .shape(Shape::arc(start, sweep, 0.55, 1.0))
                        .background(color),
                ),
            );
        }

        // Gauge/dial (270° arc)
        let gauge_value = (time * 0.5).sin() as f32 * 0.5 + 0.5; // 0-1 oscillating
        quads.push(
            Quad::new().at(522.0, row_6_y).size(76.0, 76.0).with_style(
                Style::new()
                    .shape(Shape::arc(-TAU * 3.0 / 8.0, TAU * 3.0 / 4.0, 0.75, 1.0))
                    .background(Color::srgba(0.3, 0.3, 0.35, 1.0)),
            ),
        );
        // Gauge fill
        quads.push(
            Quad::new()
                .at(522.0, row_6_y)
                .z(0.001)
                .size(76.0, 76.0)
                .with_style(
                    Style::new()
                        .shape(Shape::arc(
                            -TAU * 3.0 / 8.0,
                            TAU * 3.0 / 4.0 * gauge_value,
                            0.75,
                            1.0,
                        ))
                        .background(Color::srgba(0.3, 0.9, 0.5, 1.0)),
                ),
        );

        // Semicircle
        quads.push(
            Quad::new().at(640.0, row_6_y).size(76.0, 76.0).with_style(
                Style::new()
                    .shape(Shape::semicircle(TriangleDirection::Down))
                    .background(Color::srgba(0.7, 0.5, 0.9, 1.0))
                    .shadow(6.0, Color::srgba(0.2, 0.1, 0.3, 0.3), [2.0, 3.0]),
            ),
        );
    }

    // =========================================================================
    // Row 7: High-vertex polygons (24-vertex limit showcase)
    // =========================================================================

    // 24-gon (visually indistinguishable from a circle at UI sizes)
    quads.push(
        Quad::new().at(50.0, row_7_y).size(74.0, 74.0).with_style(
            Style::new()
                .shape(Shape::regular_polygon(24))
                .background(Color::srgba(0.3, 0.7, 0.9, 1.0))
                .shadow(8.0, Color::srgba(0.0, 0.2, 0.4, 0.4), [2.0, 4.0]),
        ),
    );

    // Dodecagon (12-sided)
    quads.push(
        Quad::new().at(168.0, row_7_y).size(74.0, 74.0).with_style(
            Style::new()
                .shape(Shape::regular_polygon(12))
                .background(Color::srgba(0.5, 0.8, 0.4, 1.0))
                .border(2.0, Color::WHITE.with_alpha(0.3))
                .shadow(8.0, Color::srgba(0.1, 0.3, 0.0, 0.4), [2.0, 4.0]),
        ),
    );

    // 12-pointed star (needs 24 vertices: inner + outer for each point)
    quads.push(
        Quad::new().at(284.0, row_7_y).size(78.0, 78.0).with_style(
            Style::new()
                .shape(Shape::star(12, 0.7))
                .background(Color::srgba(0.95, 0.8, 0.2, 1.0))
                .shadow(10.0, Color::srgba(0.4, 0.3, 0.0, 0.4), [2.0, 4.0]),
        ),
    );

    // 8-pointed star (16 vertices)
    quads.push(
        Quad::new().at(404.0, row_7_y).size(74.0, 74.0).with_style(
            Style::new()
                .shape(Shape::star(8, 0.5))
                .background(Color::srgba(0.9, 0.4, 0.6, 1.0))
                .border(2.0, Color::WHITE.with_alpha(0.4))
                .shadow(8.0, Color::srgba(0.3, 0.0, 0.1, 0.4), [2.0, 4.0]),
        ),
    );

    // Rotating 12-pointed star
    let rotation_deg = (time * 30.0).rem_euclid(360.0) as f32;
    quads.push(
        Quad::new().at(520.0, row_7_y).size(78.0, 78.0).with_style(
            Style::new()
                .shape(Shape::star(12, lumina::CLASSIC_STAR_RATIO))
                .background(Color::srgba(0.6, 0.3, 0.9, 1.0))
                .rotate_degrees(rotation_deg)
                .transform_origin(0.5, 0.5)
                .shadow(10.0, Color::srgba(0.2, 0.0, 0.4, 0.4), [2.0, 4.0]),
        ),
    );

    // 18-sided polygon (only possible with 24-vertex limit)
    quads.push(
        Quad::new().at(640.0, row_7_y).size(74.0, 74.0).with_style(
            Style::new()
                .shape(Shape::regular_polygon(18))
                .background(Color::srgba(0.8, 0.6, 0.3, 1.0))
                .border(2.0, Color::srgba(1.0, 0.9, 0.7, 0.6))
                .shadow(8.0, Color::srgba(0.3, 0.2, 0.0, 0.4), [2.0, 4.0]),
        ),
    );

    // =========================================================================
    // Row 8: Gradient borders — the annulus painted from a gradient rather
    // than a flat colour. A conic sweep clipped to the ring reads as a rainbow
    // running around the outline; advancing its start angle spins it.
    // =========================================================================

    // Degrees per second, each reduced to one turn on its own: halving an
    // angle already reduced would jump half a turn at the wrap.
    let spin = |degrees_per_second: f64| (time * degrees_per_second).rem_euclid(360.0) as f32;

    quads.push(
        Quad::new().at(50.0, row_8_y).size(115.0, 72.0).with_style(
            Style::new()
                .corner_radius(Radius::Px(14.0))
                .background(Color::srgba(0.08, 0.08, 0.12, 1.0))
                .border_gradient(3.0, spectrum_conic(spin(60.0))),
        ),
    );

    quads.push(
        Quad::new().at(195.0, row_8_y).size(74.0, 74.0).with_style(
            Style::new()
                .shape(Shape::hexagon())
                .border_gradient(4.0, spectrum_conic(-spin(60.0))),
        ),
    );

    quads.push(
        Quad::new().at(305.0, row_8_y).size(74.0, 74.0).with_style(
            Style::new()
                .shape(Shape::Ellipse)
                .background(Color::srgba(0.08, 0.08, 0.12, 1.0))
                .border_gradient(6.0, spectrum_conic(spin(30.0))),
        ),
    );

    // A linear gradient border runs across the box rather than around it, and
    // a translucent one tints the colour underneath instead of replacing it.
    quads.push(
        Quad::new().at(420.0, row_8_y).size(115.0, 72.0).with_style(
            Style::new().corner_radius(Radius::Xl).border_gradient(
                4.0,
                Gradient::linear(45.0)
                    .stop(Color::srgba(1.0, 0.35, 0.0, 1.0), 0.0)
                    .stop(Color::srgba(0.0, 0.5, 1.0, 1.0), 1.0)
                    .build(),
            ),
        ),
    );

    quads.push(
        Quad::new().at(570.0, row_8_y).size(115.0, 72.0).with_style(
            Style::new()
                .corner_radius(Radius::Xl)
                .border_gradient(
                    5.0,
                    Gradient::linear(0.0)
                        .stop(Color::WHITE.with_alpha(0.0), 0.0)
                        .stop(Color::WHITE.with_alpha(0.9), 1.0)
                        .build(),
                )
                .border(5.0, Color::srgba(0.8, 0.1, 0.3, 1.0)),
        ),
    );

    quads
}

#[cfg(feature = "text")]
fn queue_labels(renderer: &mut lumina::Renderer, width: f32) {
    renderer
        .text("Lumina Shape Primitives")
        .at(50.0, 10.0)
        .size(16.0)
        .color(Color::WHITE)
        .queue();

    renderer
        .text("Q/Esc: Quit")
        .at((width - 135.0).max(260.0), 12.0)
        .size(13.0)
        .color(Color::srgba(0.65, 0.7, 0.8, 1.0))
        .queue();

    for (y, label) in ROW_Y.iter().zip(ROW_LABELS.iter()) {
        renderer
            .text(label)
            .at(50.0, y - 18.0)
            .size(12.0)
            .color(Color::srgba(0.68, 0.72, 0.82, 1.0))
            .queue();
    }
}

/// A closed hue sweep starting at `start_degrees`, for a seamless rainbow ring.
fn spectrum_conic(start_degrees: f32) -> GradientDefinition {
    Gradient::conic()
        .start_angle(start_degrees)
        .stop(Color::srgba(1.0, 0.0, 0.0, 1.0), 0.0)
        .stop(Color::srgba(1.0, 1.0, 0.0, 1.0), 0.166)
        .stop(Color::srgba(0.0, 1.0, 0.0, 1.0), 0.333)
        .stop(Color::srgba(0.0, 1.0, 1.0, 1.0), 0.5)
        .stop(Color::srgba(0.0, 0.0, 1.0, 1.0), 0.666)
        .stop(Color::srgba(1.0, 0.0, 1.0, 1.0), 0.833)
        .stop(Color::srgba(1.0, 0.0, 0.0, 1.0), 1.0)
        .build()
}

struct ShapesApp;

impl App for ShapesApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina v{} - Shape Primitives Demo", lumina::VERSION);
        println!("Press Q or Escape to quit");
        println!();
        println!("Row 1: RoundedRect, Ellipse, Triangle, Hexagon, Star, Octagon");
        println!("Row 2: Triangle directions, Rotating hexagon, Pulsing star, Diamond");
        println!("Row 3: Callouts (tooltip shapes) with pointers on each edge");
        println!("Row 4: Lines (solid, dashed, dotted), Chevron, Arrow");
        println!("Row 5: Polylines (step, zigzag, L-shape, U-shape, S-curve)");
        println!("Row 6: Arcs (progress ring, spinner, pie chart, donut, gauge, semicircle)");
        println!("Row 7: High-vertex polygons (24-gon, dodecagon, 12-pointed stars, 18-gon)");
        println!("Row 8: Gradient borders (spinning conic rainbows, linear, tinted solid)");
        Ok(())
    }

    // Several shapes rotate and pulse; redraw every visible frame.
    fn is_animating(&self) -> bool {
        true
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state.is_pressed()
            && let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key
        {
            cx.exit();
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let quads = create_shapes(frame.width, frame.height, frame.time);
        #[cfg(feature = "text")]
        queue_labels(frame.renderer, frame.width);
        frame
            .renderer
            .frame(
                wgpu::Color {
                    r: 0.05,
                    g: 0.05,
                    b: 0.08,
                    a: 1.0,
                },
                frame.time,
            )?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina - Shape Primitives")
        .size(800, 850)
        .run(ShapesApp)
        .expect("event loop failed");
}
