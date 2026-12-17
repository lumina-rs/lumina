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

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    AlignItems, Color, JustifyContent, Overflow, Radius, Shape, Space, TextTier, View, ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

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
                .corner_radius(Radius::Px(16.0))
                .padding(Space::Xl)
                .column()
                .gap(Space::Lg)
                .flex_grow(1.0)
        })
        .child(
            View::new()
                .with_style(|s| s.column().gap(Space::Sm))
                .child(
                    View::new()
                        .text(label)
                        .text_tier(TextTier::Subtitle)
                        .text_color(theme.title),
                )
                .child(
                    View::new()
                        .text(description)
                        .text_tier(TextTier::Caption)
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
                .with_style(|s| s.size(140.0, 140.0).column().gap(Space::Px(0.0)))
                // Horizontal stripes
                .child(
                    View::new().with_style(|s| s.width(140.0).height(28.0).background(theme.red)),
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
                    View::new().with_style(|s| s.width(140.0).height(28.0).background(theme.green)),
                )
                .child(
                    View::new().with_style(|s| s.width(140.0).height(28.0).background(theme.blue)),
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
        .with_style(|s| {
            s.size(150.0, 150.0)
                .clip_shape(hex)
                .overflow(Overflow::Hidden)
        })
        // Gradient-like content: concentric boxes
        .child(
            View::new()
                .with_style(|s| s.size(150.0, 150.0).background(theme.purple).center())
                .child(
                    View::new()
                        .with_style(|s| s.size(110.0, 110.0).background(theme.blue).center())
                        .child(
                            View::new()
                                .with_style(|s| {
                                    s.size(70.0, 70.0).background(theme.accent).center()
                                })
                                .child(
                                    View::new()
                                        .with_style(|s| s.size(30.0, 30.0).background(theme.green)),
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
                .with_style(|s| s.size(150.0, 140.0).column().gap(Space::Px(0.0)))
                .child(
                    View::new().with_style(|s| s.width(150.0).flex_grow(1.0).background(theme.red)),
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
    let clipped_container =
        View::new()
            .with_style(|s| {
                s.size(160.0, 120.0)
                    .corner_radius(Radius::Px(20.0))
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
                            .with_style(|s| s.size(120.0, 100.0).column().gap(Space::Px(0.0)))
                            .child(View::new().with_style(|s| {
                                s.width(120.0).flex_grow(1.0).background(theme.accent)
                            }))
                            .child(View::new().with_style(|s| {
                                s.width(120.0).flex_grow(1.0).background(theme.purple)
                            }))
                            .child(View::new().with_style(|s| {
                                s.width(120.0).flex_grow(1.0).background(theme.orange)
                            })),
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
                .gap(Space::Xl)
                .padding(Space::Xxl)
                .background(theme.bg)
        })
        // Title
        .child(
            View::new()
                .with_style(|s| s.column().gap(Space::Sm))
                .child(
                    View::new()
                        .text("Path-Based Clipping")
                        .text_tier(TextTier::Title)
                        .text_color(theme.title),
                )
                .child(
                    View::new()
                        .text("clip_shape masks children to arbitrary SDF shapes via GPU stencil buffer")
                        .text_tier(TextTier::Caption)
                        .text_color(theme.subtitle),
                ),
        )
        // Demo cards row
        .child(
            View::new()
                .with_style(|s| {
                    s.row()
                        .gap(Space::Xl)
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

/// Static demo — the clipped shapes don't animate, so the runner renders
/// once and then idles until an event arrives.
struct ClipShapeApp;

impl App for ClipShapeApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina Clip Shape Demo");
        println!("======================");
        println!("Demonstrates path-based clipping with GPU stencil buffer.");
        println!();
        println!("Press Q or Escape to quit.");
        Ok(())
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
        let (w, h) = (frame.width, frame.height);

        // Build and layout the view tree for the current window size.
        let ui = build_ui(w, h);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");
        frame
            .renderer
            .layout_view_tree(&mut tree, w, h, frame.dt)
            .expect("layout failed");

        // Render using the clipped path (stencil + scissor).
        let clear_color = wgpu::Color {
            r: 0.07,
            g: 0.07,
            b: 0.10,
            a: 1.0,
        };
        frame
            .renderer
            .frame(clear_color, 0.0)?
            .animated_clipped_view_tree(&mut tree, 0.0)
            .present()?;
        Ok(())
    }
}

// ============================================================================
// Main
// ============================================================================

fn main() {
    AppLoop::new("Lumina - Clip Shape Demo")
        .size(1000, 600)
        .run(ClipShapeApp)
        .expect("event loop failed");
}
