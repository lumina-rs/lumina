//! Alpha mask demo - smooth SDF-based content masking.
//!
//! Demonstrates alpha masks that clip children through offscreen rendering (RTT)
//! with smooth SDF falloff, unlike stencil-based clipping which produces hard edges.
//!
//! Showcase:
//! - **Elliptical mask**: Circular content reveal with smooth anti-aliased edge
//! - **Soft rounded rect**: Large feather for gradient-like edge fade
//! - **Hexagonal mask**: Non-rectangular mask shape
//! - **Star mask**: Complex polygon with feathered edges
//! - **High feather**: Dramatic vignette-style edge softness
//! - **Comparison**: clip_shape (hard) vs alpha_mask (soft) side by side
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, Overflow, Renderer, Shape, View, ViewTree,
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
    red: Color,
    orange: Color,
    yellow: Color,
    green: Color,
    blue: Color,
    purple: Color,
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::new(0.07, 0.07, 0.10, 1.0),
            card: Color::new(0.12, 0.12, 0.16, 1.0),
            red: Color::new(0.90, 0.30, 0.30, 1.0),
            orange: Color::new(0.95, 0.60, 0.20, 1.0),
            yellow: Color::new(0.95, 0.85, 0.25, 1.0),
            green: Color::new(0.30, 0.80, 0.45, 1.0),
            blue: Color::new(0.30, 0.50, 0.95, 1.0),
            purple: Color::new(0.60, 0.35, 0.90, 1.0),
        }
    }
}

// ============================================================================
// Content builders
// ============================================================================

/// Creates colorful horizontal stripes as content to be masked.
fn color_stripes(theme: &Theme, size: f32) -> View {
    let stripe_h = size / 5.0;
    let colors = [theme.red, theme.orange, theme.green, theme.blue, theme.purple];

    let mut container = View::new()
        .with_style(|s| s.size(size, size).column());

    for &color in &colors {
        container = container.child(
            View::new()
                .with_style(move |s| s.width(size).height(stripe_h).background(color)),
        );
    }
    container
}

/// A labeled card containing a demo.
fn demo_card(theme: &Theme, label: &str, content: View) -> View {
    View::new()
        .with_style(|s| {
            s.background(theme.card)
                .corner_radius(16.0)
                .padding(16.0)
                .column()
                .gap(12.0)
                .flex_grow(1.0)
                .align(AlignItems::Center)
        })
        .child(
            View::new()
                .text(label)
                .font_size(13.0)
                .text_color(Color::new(0.65, 0.65, 0.72, 1.0)),
        )
        .child(
            View::new()
                .with_style(|s| s.flex_grow(1.0).center())
                .child(content),
        )
}

// ============================================================================
// Demo panels
// ============================================================================

/// Elliptical alpha mask — smooth circular content reveal.
fn ellipse_mask_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .alpha_mask(Shape::Ellipse)
                .alpha_mask_feather(2.0)
        })
        .child(color_stripes(theme, 140.0));

    demo_card(theme, "Ellipse (feather: 2px)", masked)
}

/// Rounded rect with large feather — gradient-like edge fade.
fn soft_rect_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .corner_radius(20.0)
                .alpha_mask(Shape::RoundedRect)
                .alpha_mask_feather(16.0)
        })
        .child(color_stripes(theme, 140.0));

    demo_card(theme, "Rounded Rect (feather: 16px)", masked)
}

/// Hexagonal alpha mask.
fn hexagon_mask_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .alpha_mask(Shape::hexagon())
                .alpha_mask_feather(2.0)
        })
        .child(color_stripes(theme, 140.0));

    demo_card(theme, "Hexagon (feather: 2px)", masked)
}

/// Star alpha mask with feathered edge.
fn star_mask_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .alpha_mask(Shape::star(5, lumina::CLASSIC_STAR_RATIO))
                .alpha_mask_feather(4.0)
        })
        .child(color_stripes(theme, 140.0));

    demo_card(theme, "Star (feather: 4px)", masked)
}

/// Very high feather — vignette effect.
fn vignette_demo(theme: &Theme) -> View {
    let masked = View::new()
        .with_style(|s| {
            s.size(140.0, 140.0)
                .alpha_mask(Shape::RoundedRect)
                .alpha_mask_feather(40.0)
        })
        .child(color_stripes(theme, 140.0));

    demo_card(theme, "Vignette (feather: 40px)", masked)
}

/// Side-by-side: hard clip_shape vs soft alpha_mask.
fn comparison_demo(theme: &Theme) -> View {
    let hard = View::new()
        .with_style(|s| {
            s.size(100.0, 100.0)
                .clip_shape(Shape::Ellipse)
                .overflow(Overflow::Hidden)
        })
        .child(color_stripes(theme, 100.0));

    let soft = View::new()
        .with_style(|s| {
            s.size(100.0, 100.0)
                .alpha_mask(Shape::Ellipse)
                .alpha_mask_feather(8.0)
        })
        .child(color_stripes(theme, 100.0));

    let content = View::new()
        .with_style(|s| s.row().gap(16.0).center())
        .child(
            View::new()
                .with_style(|s| s.column().gap(4.0).align(AlignItems::Center))
                .child(hard)
                .child(
                    View::new()
                        .text("clip_shape")
                        .font_size(11.0)
                        .text_color(Color::new(0.5, 0.5, 0.55, 1.0)),
                ),
        )
        .child(
            View::new()
                .with_style(|s| s.column().gap(4.0).align(AlignItems::Center))
                .child(soft)
                .child(
                    View::new()
                        .text("alpha_mask (8px)")
                        .font_size(11.0)
                        .text_color(Color::new(0.5, 0.5, 0.55, 1.0)),
                ),
        );

    demo_card(theme, "Hard vs Soft Comparison", content)
}

// ============================================================================
// Root layout
// ============================================================================

fn build_ui(_w: f32, _h: f32) -> View {
    let theme = Theme::dark();

    View::new()
        .with_style(|s| {
            s.background(theme.bg)
                .padding(24.0)
                .column()
                .gap(16.0)
                .center()
                .align(AlignItems::Stretch)
                .flex_grow(1.0)
        })
        // Row 1: Basic shape masks
        .child(
            View::new()
                .with_style(|s| s.row().gap(16.0).flex_grow(1.0))
                .child(ellipse_mask_demo(&theme))
                .child(soft_rect_demo(&theme))
                .child(hexagon_mask_demo(&theme)),
        )
        // Row 2: Advanced masks
        .child(
            View::new()
                .with_style(|s| s.row().gap(16.0).flex_grow(1.0))
                .child(star_mask_demo(&theme))
                .child(vignette_demo(&theme))
                .child(comparison_demo(&theme)),
        )
}

// ============================================================================
// App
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
        if self.window.is_some() {
            return;
        }

        let attrs = WindowAttributes::default()
            .with_title("Lumina - Alpha Mask Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(900, 600));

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

        println!("Lumina v{} - Alpha Mask Demo", lumina::VERSION);
        println!("Press Q or Escape to quit");
        println!();
        println!("Row 1: Ellipse, Soft Rounded Rect, Hexagon");
        println!("Row 2: Star, Vignette, Hard vs Soft Comparison");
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

                // Build and layout the view tree
                let ui = build_ui(w, h);
                let mut tree = ViewTree::new(ui).expect("failed to create view tree");

                renderer
                    .layout_view_tree(&mut tree, w, h)
                    .expect("layout failed");

                // Render using clipped path (stencil + alpha mask + scissor)
                let clear = wgpu::Color {
                    r: 0.07,
                    g: 0.07,
                    b: 0.10,
                    a: 1.0,
                };

                let result = renderer
                    .frame(clear, time)
                    .map(|frame| {
                        frame
                            .animated_clipped_view_tree(&tree, 0.0)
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

fn main() {
    env_logger::init();
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
