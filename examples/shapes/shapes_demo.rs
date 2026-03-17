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
//!
//! All shapes support the same effects as rectangles: shadows, borders, rotation, skew.
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::api::Color;
use lumina::{
    CalloutConfig, Edge, JoinStyle, Quad, Renderer, Shape, StrokePattern, Style, TriangleDirection,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

fn create_shapes(width: f32, height: f32, time: f32) -> Vec<Quad> {
    let mut quads = Vec::new();

    // Dark background
    quads.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(width, height)
            .color(Color::srgba(0.05, 0.05, 0.08, 1.0)),
    );

    // Title row labels with y offset
    let _label_y = 15.0;
    let row_1_y = 45.0;
    let row_2_y = 170.0;
    let row_3_y = 295.0;
    let row_4_y = 420.0;
    let row_5_y = 545.0;
    let row_6_y = 670.0;
    let row_7_y = 800.0;

    // =========================================================================
    // Row 1: Basic shapes - RoundedRect, Ellipse, Triangle, Hexagon, Star
    // =========================================================================

    // RoundedRect (default shape - for comparison)
    quads.push(
        Quad::new()
            .at(50.0, row_1_y)
            .size(100.0, 80.0)
            .color(Color::srgba(0.3, 0.5, 0.9, 1.0))
            .corner_radius(12.0)
            .shadow(8.0, Color::srgba(0.0, 0.0, 0.2, 0.4), [2.0, 4.0]),
    );

    // Ellipse
    quads.push(
        Quad::new()
            .at(180.0, row_1_y)
            .size(100.0, 80.0)
            .with_style(
                Style::new()
                    .shape(Shape::Ellipse)
                    .background(Color::srgba(0.5, 0.3, 0.8, 1.0))
                    .shadow(8.0, Color::srgba(0.2, 0.0, 0.3, 0.4), [2.0, 4.0]),
            ),
    );

    // Triangle (down - dropdown indicator)
    quads.push(
        Quad::new()
            .at(310.0, row_1_y)
            .size(80.0, 70.0)
            .with_style(
                Style::new()
                    .shape(Shape::triangle(TriangleDirection::Down))
                    .background(Color::srgba(0.9, 0.4, 0.3, 1.0))
                    .shadow(8.0, Color::srgba(0.3, 0.0, 0.0, 0.4), [2.0, 4.0]),
            ),
    );

    // Hexagon
    quads.push(
        Quad::new()
            .at(420.0, row_1_y)
            .size(90.0, 80.0)
            .with_style(
                Style::new()
                    .shape(Shape::hexagon())
                    .background(Color::srgba(0.3, 0.8, 0.5, 1.0))
                    .shadow(8.0, Color::srgba(0.0, 0.3, 0.1, 0.4), [2.0, 4.0]),
            ),
    );

    // Star (5-pointed)
    quads.push(
        Quad::new()
            .at(540.0, row_1_y)
            .size(90.0, 90.0)
            .with_style(
                Style::new()
                    .shape(Shape::star(5, lumina::CLASSIC_STAR_RATIO))
                    .background(Color::srgba(0.95, 0.8, 0.2, 1.0))
                    .shadow(10.0, Color::srgba(0.4, 0.3, 0.0, 0.4), [2.0, 4.0]),
            ),
    );

    // Octagon
    quads.push(
        Quad::new()
            .at(660.0, row_1_y)
            .size(80.0, 80.0)
            .with_style(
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
                .at(50.0 + (i as f32 * 90.0), row_2_y)
                .size(70.0, 70.0)
                .with_style(
                    Style::new()
                        .shape(Shape::triangle(*dir))
                        .background(*color)
                        .border(2.0, Color::WHITE.with_alpha(0.5)),
                ),
        );
    }

    // Rotating hexagon
    let rotation_deg = time * 45.0;
    quads.push(
        Quad::new()
            .at(420.0, row_2_y)
            .size(80.0, 80.0)
            .with_style(
                Style::new()
                    .shape(Shape::hexagon())
                    .background(Color::srgba(0.4, 0.7, 0.9, 1.0))
                    .rotate_degrees(rotation_deg)
                    .transform_origin(0.5, 0.5),
            ),
    );

    // Pulsing star
    let scale = 1.0 + (time * 2.0).sin() * 0.15;
    quads.push(
        Quad::new()
            .at(530.0, row_2_y)
            .size(80.0 * scale, 80.0 * scale)
            .with_style(
                Style::new()
                    .shape(Shape::star(6, 0.5))
                    .background(Color::srgba(0.9, 0.5, 0.2, 1.0))
                    .shadow(12.0, Color::srgba(0.4, 0.2, 0.0, 0.5), [0.0, 4.0]),
            ),
    );

    // Diamond
    quads.push(
        Quad::new()
            .at(650.0, row_2_y)
            .size(70.0, 90.0)
            .with_style(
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
            .pointer_size(14.0, 10.0)
            .build(150.0, 90.0);
        quads.push(
            Quad::new()
                .at(50.0 + (i as f32 * 170.0), row_3_y)
                .size(150.0, 90.0)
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
            .at(50.0, row_4_y)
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
            .at(50.0, row_4_y + 30.0)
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
            .at(50.0, row_4_y + 60.0)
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
        Quad::new()
            .at(240.0, row_4_y)
            .size(3.0, 80.0)
            .with_style(
                Style::new()
                    .shape(Shape::line_vertical())
                    .background(Color::srgba(0.5, 0.8, 0.4, 1.0)),
            ),
    );

    // Diagonal lines
    quads.push(
        Quad::new()
            .at(280.0, row_4_y)
            .size(100.0, 80.0)
            .with_style(
                Style::new()
                    .shape(Shape::line_diagonal_down())
                    .background(Color::srgba(0.8, 0.4, 0.6, 1.0)),
            ),
    );

    quads.push(
        Quad::new()
            .at(400.0, row_4_y)
            .size(100.0, 80.0)
            .with_style(
                Style::new()
                    .shape(Shape::line_diagonal_up())
                    .background(Color::srgba(0.6, 0.4, 0.8, 1.0)),
            ),
    );

    // Chevron (arrow shape)
    quads.push(
        Quad::new()
            .at(530.0, row_4_y)
            .size(60.0, 80.0)
            .with_style(
                Style::new()
                    .shape(Shape::chevron(TriangleDirection::Right, 0.4))
                    .background(Color::srgba(0.3, 0.7, 0.9, 1.0))
                    .shadow(6.0, Color::srgba(0.0, 0.2, 0.3, 0.4), [2.0, 3.0]),
            ),
    );

    // Arrow
    quads.push(
        Quad::new()
            .at(620.0, row_4_y)
            .size(100.0, 60.0)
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
    if let Ok(step_path) =
        Shape::polyline(&[(0.0, 0.5), (0.4, 0.5), (0.4, 0.0), (1.0, 0.0)], 0.06, JoinStyle::Miter)
    {
        quads.push(
            Quad::new()
                .at(50.0, row_5_y)
                .size(140.0, 80.0)
                .with_style(
                    Style::new()
                        .shape(step_path)
                        .background(Color::srgba(0.4, 0.7, 0.9, 1.0))
                        .shadow(4.0, Color::srgba(0.0, 0.2, 0.3, 0.3), [1.0, 2.0]),
                ),
        );
    }

    // Zigzag connector
    if let Ok(zigzag) = Shape::polyline(
        &[
            (0.0, 0.8),
            (0.33, 0.2),
            (0.66, 0.8),
            (1.0, 0.2),
        ],
        0.05,
        JoinStyle::Miter,
    ) {
        quads.push(
            Quad::new()
                .at(220.0, row_5_y)
                .size(150.0, 80.0)
                .with_style(
                    Style::new()
                        .shape(zigzag)
                        .background(Color::srgba(0.9, 0.5, 0.3, 1.0))
                        .shadow(4.0, Color::srgba(0.3, 0.1, 0.0, 0.3), [1.0, 2.0]),
                ),
        );
    }

    // L-shaped connector
    if let Ok(l_shape) =
        Shape::polyline(&[(0.0, 0.0), (0.0, 1.0), (1.0, 1.0)], 0.08, JoinStyle::Miter)
    {
        quads.push(
            Quad::new()
                .at(400.0, row_5_y)
                .size(90.0, 80.0)
                .with_style(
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
            Quad::new()
                .at(520.0, row_5_y)
                .size(100.0, 80.0)
                .with_style(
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
            Quad::new()
                .at(650.0, row_5_y)
                .size(120.0, 80.0)
                .with_style(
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
        let progress = (time * 0.3).fract();
        quads.push(
            Quad::new()
                .at(30.0, row_6_y)
                .size(100.0, 100.0)
                .with_style(
                    Style::new()
                        .shape(Shape::progress_ring(progress))
                        .background(Color::srgba(0.3, 0.7, 0.95, 1.0))
                        .shadow(6.0, Color::srgba(0.0, 0.3, 0.6, 0.3), [2.0, 3.0]),
                ),
        );

        // Animated spinner (rotating arc with gap)
        let spin_start = time * 3.0;
        quads.push(
            Quad::new()
                .at(160.0, row_6_y)
                .size(100.0, 100.0)
                .with_style(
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
                Quad::new()
                    .at(290.0, row_6_y)
                    .size(100.0, 100.0)
                    .with_style(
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
                Quad::new()
                    .at(420.0, row_6_y)
                    .size(100.0, 100.0)
                    .with_style(
                        Style::new()
                            .shape(Shape::arc(start, sweep, 0.55, 1.0))
                            .background(color),
                    ),
            );
        }

        // Gauge/dial (270° arc)
        let gauge_value = (time * 0.5).sin() * 0.5 + 0.5; // 0-1 oscillating
        quads.push(
            Quad::new()
                .at(550.0, row_6_y)
                .size(100.0, 100.0)
                .with_style(
                    Style::new()
                        .shape(Shape::arc(
                            -TAU * 3.0 / 8.0,
                            TAU * 3.0 / 4.0,
                            0.75,
                            1.0,
                        ))
                        .background(Color::srgba(0.3, 0.3, 0.35, 1.0)),
                ),
        );
        // Gauge fill
        quads.push(
            Quad::new()
                .at(550.0, row_6_y)
                .z(0.001)
                .size(100.0, 100.0)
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
            Quad::new()
                .at(680.0, row_6_y)
                .size(100.0, 100.0)
                .with_style(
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
        Quad::new()
            .at(50.0, row_7_y)
            .size(90.0, 90.0)
            .with_style(
                Style::new()
                    .shape(Shape::regular_polygon(24))
                    .background(Color::srgba(0.3, 0.7, 0.9, 1.0))
                    .shadow(8.0, Color::srgba(0.0, 0.2, 0.4, 0.4), [2.0, 4.0]),
            ),
    );

    // Dodecagon (12-sided)
    quads.push(
        Quad::new()
            .at(170.0, row_7_y)
            .size(90.0, 90.0)
            .with_style(
                Style::new()
                    .shape(Shape::regular_polygon(12))
                    .background(Color::srgba(0.5, 0.8, 0.4, 1.0))
                    .border(2.0, Color::WHITE.with_alpha(0.3))
                    .shadow(8.0, Color::srgba(0.1, 0.3, 0.0, 0.4), [2.0, 4.0]),
            ),
    );

    // 12-pointed star (needs 24 vertices: inner + outer for each point)
    quads.push(
        Quad::new()
            .at(290.0, row_7_y)
            .size(100.0, 100.0)
            .with_style(
                Style::new()
                    .shape(Shape::star(12, 0.7))
                    .background(Color::srgba(0.95, 0.8, 0.2, 1.0))
                    .shadow(10.0, Color::srgba(0.4, 0.3, 0.0, 0.4), [2.0, 4.0]),
            ),
    );

    // 8-pointed star (16 vertices) — previously at the limit, now comfortable
    quads.push(
        Quad::new()
            .at(420.0, row_7_y)
            .size(90.0, 90.0)
            .with_style(
                Style::new()
                    .shape(Shape::star(8, 0.5))
                    .background(Color::srgba(0.9, 0.4, 0.6, 1.0))
                    .border(2.0, Color::WHITE.with_alpha(0.4))
                    .shadow(8.0, Color::srgba(0.3, 0.0, 0.1, 0.4), [2.0, 4.0]),
            ),
    );

    // Rotating 12-pointed star
    let rotation_deg = time * 30.0;
    quads.push(
        Quad::new()
            .at(540.0, row_7_y)
            .size(100.0, 100.0)
            .with_style(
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
        Quad::new()
            .at(670.0, row_7_y)
            .size(90.0, 90.0)
            .with_style(
                Style::new()
                    .shape(Shape::regular_polygon(18))
                    .background(Color::srgba(0.8, 0.6, 0.3, 1.0))
                    .border(2.0, Color::srgba(1.0, 0.9, 0.7, 0.6))
                    .shadow(8.0, Color::srgba(0.3, 0.2, 0.0, 0.4), [2.0, 4.0]),
            ),
    );

    quads
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Lumina - Shape Primitives")
                        .with_inner_size(winit::dpi::LogicalSize::new(800, 1040)),
                )
                .unwrap(),
        );
        let size = window.inner_size();

        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();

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
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(renderer) = &mut self.renderer else {
                    return;
                };

                let (w, h) = renderer.size();
                let time = self.start_time.elapsed().as_secs_f32();
                let quads = create_shapes(w, h, time);

                let result = renderer
                    .frame(
                        wgpu::Color {
                            r: 0.05,
                            g: 0.05,
                            b: 0.08,
                            a: 1.0,
                        },
                        time,
                    )
                    .map(|frame| frame.quads(&quads).present());

                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => eprintln!("Render error: {e}"),
                    Err(e) => eprintln!("Frame error: {e}"),
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref window) = self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
