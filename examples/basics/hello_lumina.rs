//! Basic example demonstrating SDF rendering with rounded rectangles, shadows, and borders.
//!
//! This example showcases Lumina's core rendering capabilities using the high-level
//! `Renderer` API which handles all GPU initialization automatically:
//!
//! - **Renderer**: Owns GPU state, provides simple `frame().quads().present()` API
//! - **Quad**: Fluent API for styled shapes with auto-material registration
//! - **Animations**: Bobbing, rotation effects
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::api::Color;
use lumina::{Quad, Renderer};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

fn create_quads(width: f32, height: f32, time: f32) -> Vec<Quad> {
    let mut quads = Vec::new();

    // Background card with shadow and subtle border
    quads.push(
        Quad::new()
            .at(50.0, 50.0)
            .size(width - 100.0, height - 100.0)
            .color(Color::srgba(0.1, 0.1, 0.15, 1.0))
            .corner_radii([24.0, 24.0, 24.0, 24.0])
            .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.1))
            .shadow(30.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [0.0, 10.0]),
    );

    // Animated floating card (position animated)
    let bob = (time * 2.0).sin() * 10.0;
    quads.push(
        Quad::new()
            .at(100.0, 120.0 + bob)
            .size(200.0, 150.0)
            .color(Color::srgba(0.4, 0.2, 0.8, 1.0))
            .corner_radii([16.0, 16.0, 16.0, 16.0])
            .border(2.0, Color::srgba(1.0, 1.0, 1.0, 0.3))
            .shadow(20.0, Color::srgba(0.2, 0.0, 0.4, 0.4), [5.0, 8.0]),
    );

    // Skewed card (slanted geometry)
    quads.push(
        Quad::new()
            .at(350.0, 120.0)
            .size(180.0, 140.0)
            .color(Color::srgba(0.2, 0.6, 0.4, 1.0))
            .corner_radii([12.0, 12.0, 12.0, 12.0])
            .shadow(15.0, Color::srgba(0.0, 0.2, 0.1, 0.3), [4.0, 6.0])
            .skew(0.2),
    );

    // Rotating card
    let rotation_deg = time * 0.5 * 180.0 / std::f32::consts::PI;
    quads.push(
        Quad::new()
            .at(580.0, 140.0)
            .size(120.0, 120.0)
            .color(Color::srgba(0.8, 0.4, 0.2, 1.0))
            .corner_radii([8.0, 8.0, 8.0, 8.0])
            .border(3.0, Color::srgba(1.0, 0.8, 0.6, 0.5))
            .shadow(12.0, Color::srgba(0.3, 0.1, 0.0, 0.3), [3.0, 5.0])
            .rotate_degrees(rotation_deg)
            .transform_origin(0.5, 0.5),
    );

    // Wobbly/distorted card
    quads.push(
        Quad::new()
            .at(100.0, 320.0)
            .size(220.0, 160.0)
            .color(Color::srgba(0.6, 0.3, 0.5, 1.0))
            .corner_radii([20.0, 20.0, 20.0, 20.0])
            .border(2.0, Color::srgba(1.0, 0.6, 0.8, 0.4))
            .shadow(18.0, Color::srgba(0.2, 0.0, 0.1, 0.3), [4.0, 7.0])
            .distortion(5.0),
    );

    // Pills/buttons row
    let colors = [
        Color::srgba(0.9, 0.3, 0.3, 1.0),
        Color::srgba(0.3, 0.9, 0.3, 1.0),
        Color::srgba(0.3, 0.3, 0.9, 1.0),
        Color::srgba(0.9, 0.9, 0.3, 1.0),
    ];
    for (i, color) in colors.iter().enumerate() {
        quads.push(
            Quad::new()
                .at(370.0 + (i as f32 * 70.0), 350.0)
                .size(60.0, 36.0)
                .color(*color)
                .corner_radii([18.0, 18.0, 18.0, 18.0])
                .shadow(8.0, Color::srgba(0.0, 0.0, 0.0, 0.2), [2.0, 3.0]),
        );
    }

    // Mixed corner radii card
    quads.push(
        Quad::new()
            .at(370.0, 420.0)
            .size(260.0, 80.0)
            .color(Color::srgba(0.15, 0.15, 0.2, 1.0))
            .corner_radii([0.0, 40.0, 0.0, 40.0])
            .border(2.0, Color::srgba(0.5, 0.5, 0.6, 0.5))
            .shadow(10.0, Color::srgba(0.0, 0.0, 0.0, 0.25), [0.0, 4.0]),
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
                        .with_title("Lumina - Hello")
                        .with_inner_size(winit::dpi::LogicalSize::new(800, 600)),
                )
                .unwrap(),
        );
        let size = window.inner_size();

        // Renderer handles ALL GPU initialization - device, queue, surface, compositor
        // Scale factor is automatically extracted from the window for HiDPI support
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

        println!("Lumina v{} - Hello", lumina::VERSION);
        println!("Press Q or Escape to quit");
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
                let quads = create_quads(w, h, time);

                // That's it! One call to render everything.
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
