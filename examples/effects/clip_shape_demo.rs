//! Clip Shape Demo - Path-Based Clipping
//!
//! Demonstrates `clip_shape` on Views to mask children to arbitrary shapes:
//!
//! - **Ellipse clip**: Circular avatar-style clipping
//! - **Polygon clip**: Hexagonal frame
//! - **Nested clips**: Ellipse inside a rounded rect clip
//! - **Overflow::Hidden + clip_shape**: Combined scissor + stencil
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, JustifyContent, Overflow, Renderer, Shape, View, ViewTree,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Theme
// ============================================================================

struct Theme {
    bg: Color,
    card: Color,
    title: Color,
    subtitle: Color,
    accent: Color,
    red: Color,
    green: Color,
    blue: Color,
    purple: Color,
    orange: Color,
    yellow: Color,
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::srgba(0.07, 0.07, 0.10, 1.0),
            card: Color::srgba(0.12, 0.12, 0.16, 1.0),
            title: Color::srgba(0.95, 0.95, 0.97, 1.0),
            subtitle: Color::srgba(0.55, 0.55, 0.62, 1.0),
            accent: Color::srgba(0.35, 0.55, 0.95, 1.0),
            red: Color::srgba(0.90, 0.30, 0.30, 1.0),
            green: Color::srgba(0.30, 0.80, 0.45, 1.0),
            blue: Color::srgba(0.30, 0.50, 0.95, 1.0),
            purple: Color::srgba(0.60, 0.35, 0.90, 1.0),
            orange: Color::srgba(0.95, 0.60, 0.20, 1.0),
            yellow: Color::srgba(0.95, 0.85, 0.25, 1.0),
        }
    }
}

// ============================================================================
// UI Builders
// ============================================================================

/// A labeled card that contains a demo
fn demo_card(theme: &Theme, label: &str, description: &str, content: View) -> View {
    View::new()
        .with_style(|s| {
            s.background(theme.card)
                .corner_radius(16.0)
                .padding(24.0)
                .column()
                .gap(16.0)
                .flex_grow(1.0)
        })
        .child(
            View::new()
                .with_style(|s| s.column().gap(4.0))
                .child(
                    View::new()
                        .text(label)
                        .font_size(18.0)
                        .text_color(theme.title),
                )
                .child(
                    View::new()
                        .text(description)
                        .font_size(12.0)
                        .text_color(theme.subtitle),
                ),
        )
        .child(
            View::new()
                .with_style(|s| s.flex_grow(1.0).center())
                .child(content),
        )
}

/// Demo 1: Ellipse clip - circular avatar
fn ellipse_clip_demo(theme: &Theme) -> View {
    // A square container clipped to an ellipse, containing colorful stripes
    let clipped_container = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .clip_shape(Shape::Ellipse)
                .overflow(Overflow::Hidden)
        })
        // Colorful content inside the circle
        .child(
            View::new()
                .with_style(|s| s.size(140.0, 140.0).column())
                // Horizontal stripes
                .child(
                    View::new()
                        .with_style(|s| s.width(140.0).height(28.0).background(theme.red)),
                )
                .child(
                    View::new()
                        .with_style(|s| s.width(140.0).height(28.0).background(theme.orange)),
                )
                .child(
                    View::new()
                        .with_style(|s| s.width(140.0).height(28.0).background(theme.yellow)),
                )
                .child(
                    View::new()
                        .with_style(|s| s.width(140.0).height(28.0).background(theme.green)),
                )
                .child(
                    View::new()
                        .with_style(|s| s.width(140.0).height(28.0).background(theme.blue)),
                ),
        );

    demo_card(
        theme,
        "Ellipse Clip",
        "clip_shape(Shape::Ellipse)",
        clipped_container,
    )
}

/// Demo 2: Hexagon clip
fn hexagon_clip_demo(theme: &Theme) -> View {
    let hex = Shape::hexagon();

    let clipped_container = View::new()
        .with_style(|s| s.size(150.0, 150.0).clip_shape(hex).overflow(Overflow::Hidden))
        // Gradient-like content: concentric boxes
        .child(
            View::new()
                .with_style(|s| {
                    s.size(150.0, 150.0)
                        .background(theme.purple)
                        .center()
                })
                .child(
                    View::new()
                        .with_style(|s| {
                            s.size(110.0, 110.0)
                                .background(theme.blue)
                                .center()
                        })
                        .child(
                            View::new()
                                .with_style(|s| {
                                    s.size(70.0, 70.0)
                                        .background(theme.accent)
                                        .center()
                                })
                                .child(
                                    View::new().with_style(|s| {
                                        s.size(30.0, 30.0).background(theme.green)
                                    }),
                                ),
                        ),
                ),
        );

    demo_card(
        theme,
        "Hexagon Clip",
        "clip_shape(Shape::hexagon())",
        clipped_container,
    )
}

/// Demo 3: Triangle clip
fn triangle_clip_demo(theme: &Theme) -> View {
    use lumina::TriangleDirection;

    let clipped_container = View::new()
        .with_style(|s| {
            s.size(150.0, 140.0)
                .clip_shape(Shape::triangle(TriangleDirection::Up))
                .overflow(Overflow::Hidden)
        })
        // Colorful horizontal stripes clipped to triangle
        .child(
            View::new()
                .with_style(|s| s.size(150.0, 140.0).column())
                .child(
                    View::new()
                        .with_style(|s| s.width(150.0).flex_grow(1.0).background(theme.red)),
                )
                .child(
                    View::new()
                        .with_style(|s| s.width(150.0).flex_grow(1.0).background(theme.orange)),
                )
                .child(
                    View::new()
                        .with_style(|s| s.width(150.0).flex_grow(1.0).background(theme.yellow)),
                )
                .child(
                    View::new()
                        .with_style(|s| s.width(150.0).flex_grow(1.0).background(theme.green)),
                )
                .child(
                    View::new()
                        .with_style(|s| s.width(150.0).flex_grow(1.0).background(theme.blue)),
                )
                .child(
                    View::new()
                        .with_style(|s| s.width(150.0).flex_grow(1.0).background(theme.purple)),
                ),
        );

    demo_card(
        theme,
        "Triangle Clip",
        "clip_shape(Shape::triangle(Up))",
        clipped_container,
    )
}

/// Demo 4: Nested clips - ellipse inside rounded rect
fn nested_clip_demo(theme: &Theme) -> View {
    // Outer: rounded rect clip (via corner_radius + overflow hidden)
    // Inner: ellipse clip
    let clipped_container = View::new()
        .with_style(|s| {
            s.size(160.0, 120.0)
                .corner_radius(20.0)
                .overflow(Overflow::Hidden)
                .background(theme.card)
                .center()
        })
        // Inner ellipse-clipped area
        .child(
            View::new()
                .with_style(|s| {
                    s.size(120.0, 100.0)
                        .clip_shape(Shape::Ellipse)
                        .overflow(Overflow::Hidden)
                })
                .child(
                    View::new()
                        .with_style(|s| {
                            s.size(120.0, 100.0)
                                .column()
                        })
                        .child(
                            View::new().with_style(|s| {
                                s.width(120.0).flex_grow(1.0).background(theme.accent)
                            }),
                        )
                        .child(
                            View::new().with_style(|s| {
                                s.width(120.0).flex_grow(1.0).background(theme.purple)
                            }),
                        )
                        .child(
                            View::new().with_style(|s| {
                                s.width(120.0).flex_grow(1.0).background(theme.orange)
                            }),
                        ),
                ),
        );

    demo_card(
        theme,
        "Nested Clips",
        "overflow(Hidden) + clip_shape(Ellipse)",
        clipped_container,
    )
}

/// Builds the full UI
fn build_ui(w: f32, h: f32) -> View {
    let theme = Theme::dark();

    View::new()
        .with_style(|s| {
            s.width(w)
                .height(h)
                .column()
                .gap(24.0)
                .padding(32.0)
                .background(theme.bg)
        })
        // Title
        .child(
            View::new()
                .with_style(|s| s.column().gap(4.0))
                .child(
                    View::new()
                        .text("Path-Based Clipping")
                        .font_size(28.0)
                        .text_color(theme.title),
                )
                .child(
                    View::new()
                        .text("clip_shape masks children to arbitrary SDF shapes via GPU stencil buffer")
                        .font_size(13.0)
                        .text_color(theme.subtitle),
                ),
        )
        // Demo cards row
        .child(
            View::new()
                .with_style(|s| {
                    s.row()
                        .gap(20.0)
                        .flex_grow(1.0)
                        .align(AlignItems::Stretch)
                        .justify(JustifyContent::Center)
                })
                .child(ellipse_clip_demo(&theme))
                .child(hexagon_clip_demo(&theme))
                .child(triangle_clip_demo(&theme))
                .child(nested_clip_demo(&theme)),
        )
}

// ============================================================================
// Application
// ============================================================================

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
        let attrs = WindowAttributes::default()
            .with_title("Lumina - Clip Shape Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1000, 600));

        let window = Arc::new(event_loop.create_window(attrs).unwrap());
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

        println!("Lumina Clip Shape Demo");
        println!("======================");
        println!("Demonstrates path-based clipping with GPU stencil buffer.");
        println!();
        println!("Press Q or Escape to quit.");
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
                if let Some(ref mut renderer) = self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }

            WindowEvent::RedrawRequested => {
                let Some(ref mut renderer) = self.renderer else {
                    return;
                };

                let (w, h) = renderer.size();
                let time = self.start_time.elapsed().as_secs_f32();

                // Build and layout the view tree
                let ui = build_ui(w, h);
                let mut tree = ViewTree::new(ui).expect("failed to create view tree");

                // Layout with text measurement
                renderer
                    .layout_view_tree(&mut tree, w, h)
                    .expect("layout failed");

                // Render using the clipped path (stencil + scissor)
                let clear_color = wgpu::Color {
                    r: 0.07,
                    g: 0.07,
                    b: 0.10,
                    a: 1.0,
                };

                let result = renderer
                    .frame(clear_color, time)
                    .map(|frame| {
                        frame
                            .animated_clipped_view_tree(&mut tree, 0.0)
                            .present()
                    });

                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => eprintln!("Render error: {e}"),
                    Err(e) => eprintln!("Frame error: {e}"),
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

// ============================================================================
// Main
// ============================================================================

fn main() {
    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop error");
}
