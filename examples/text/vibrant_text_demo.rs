//! Vibrant (backdrop-adaptive) text demonstration.
//!
//! This example demonstrates Lumina's vibrant text API where text color
//! automatically adapts based on the luminance of the backdrop behind it,
//! similar to Apple's vibrancy effects.
//!
//! Uses the high-level `Renderer` API for simplicity.
//!
//! Controls:
//! - Q/Escape: Quit
//!
//! Note: Full vibrant text rendering requires the backdrop blur system.
//! This demo shows the API usage; the actual backdrop-adaptive effect
//! will be visible once the vibrant text pipeline is fully integrated.

use std::sync::Arc;

use lumina::{Color, Quad, Renderer, VibrantTextConfig};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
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
                        .with_title("Vibrant Text Demo")
                        .with_inner_size(winit::dpi::LogicalSize::new(900, 600)),
                )
                .unwrap(),
        );
        let size = window.inner_size();

        // Renderer handles ALL GPU initialization
        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
        ))
        .expect("Failed to create renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);

        println!("Vibrant Text Demo");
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

                let (width, height) = renderer.size();

                // Create gradient background (alternating light/dark stripes)
                let num_stripes = 8;
                let stripe_width = width / num_stripes as f32;

                let mut quads = Vec::new();
                for i in 0..num_stripes {
                    let x = i as f32 * stripe_width;
                    let luminance = if i % 2 == 0 { 0.9 } else { 0.15 };
                    quads.push(
                        Quad::new()
                            .at(x, 0.0)
                            .size(stripe_width + 1.0, height)
                            .color(Color::from_rgb(luminance, luminance, luminance)),
                    );
                }

                // Colored sections for testing vibrant text on different backgrounds
                quads.push(
                    Quad::new()
                        .at(width * 0.25, height * 0.6)
                        .size(width * 0.2, height * 0.3)
                        .color(Color::from_rgb(0.2, 0.4, 0.8)),
                );
                quads.push(
                    Quad::new()
                        .at(width * 0.55, height * 0.6)
                        .size(width * 0.2, height * 0.3)
                        .color(Color::from_rgb(0.8, 0.6, 0.2)),
                );

                // Queue text using the high-level API
                // Normal text for comparison
                renderer
                    .text("Normal Text (White)")
                    .at(20.0, 30.0)
                    .size(28.0)
                    .color(Color::WHITE)
                    .queue();

                // Vibrant text with auto settings
                renderer
                    .text("Vibrant Auto - Adapts to background!")
                    .at(20.0, 80.0)
                    .size(28.0)
                    .vibrant_auto()
                    .queue();

                // Custom vibrant text - blue tint
                renderer
                    .text("Vibrant Custom (Blue Tint)")
                    .at(20.0, 130.0)
                    .size(24.0)
                    .vibrant(VibrantTextConfig {
                        primary_color: [0.8, 0.9, 1.0, 1.0],
                        secondary_color: [0.0, 0.2, 0.4, 1.0],
                        lum_min: 0.3,
                        lum_max: 0.7,
                        contrast_boost: 0.3,
                    })
                    .queue();

                // Row of vibrant text across stripes
                for i in 0..num_stripes {
                    let x = i as f32 * stripe_width + 10.0;
                    renderer
                        .text(&format!("#{}", i + 1))
                        .at(x, 200.0)
                        .size(20.0)
                        .vibrant_auto()
                        .queue();
                }

                // Explanation
                renderer
                    .text("Vibrant text adapts color based on backdrop luminance")
                    .at(20.0, 250.0)
                    .size(16.0)
                    .vibrant_auto()
                    .queue();

                // Status note
                renderer
                    .text("Note: Full vibrancy requires backdrop blur integration")
                    .at(20.0, height - 40.0)
                    .size(14.0)
                    .color(Color::from_rgba(0.5, 0.5, 0.5, 0.8))
                    .queue();

                // Text on colored backgrounds
                renderer
                    .text("On Blue")
                    .at(width * 0.25 + 20.0, height * 0.7)
                    .size(18.0)
                    .vibrant_auto()
                    .queue();

                renderer
                    .text("On Orange")
                    .at(width * 0.55 + 20.0, height * 0.7)
                    .size(18.0)
                    .vibrant_auto()
                    .queue();

                // Render
                let result = renderer
                    .frame(
                        wgpu::Color {
                            r: 0.3,
                            g: 0.3,
                            b: 0.35,
                            a: 1.0,
                        },
                        0.0,
                    )
                    .map(|frame| frame.quads(&quads).present());

                match result {
                    Ok(Ok(())) => {}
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
}

fn main() {
    env_logger::init();
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
