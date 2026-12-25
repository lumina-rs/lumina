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

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::Quad;
use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

fn create_quads(width: f32, height: f32, time: f64) -> Vec<Quad> {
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
    let bob = (time * 2.0).sin() as f32 * 10.0;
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
    let rotation_deg = (time * 0.5).to_degrees().rem_euclid(360.0) as f32;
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

struct HelloApp;

impl App for HelloApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina v{} - Hello", lumina::VERSION);
        println!("Press Q or Escape to quit");
        Ok(())
    }

    // Cards bob and rotate continuously; redraw every visible frame.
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
        let quads = create_quads(frame.width, frame.height, frame.time);

        #[cfg(feature = "text")]
        {
            frame
                .renderer
                .text("Hello, Lumina")
                .at(80.0, 72.0)
                .size(22.0)
                .color(Color::WHITE)
                .queue();
            frame
                .renderer
                .text("GPU-rendered SDF shapes: bobbing, skew, rotation, distortion, pills & mixed radii")
                .at(80.0, frame.height - 84.0)
                .size(13.0)
                .max_width((frame.width - 160.0).max(160.0))
                .color(Color::srgba(0.72, 0.76, 0.86, 0.9))
                .queue();
        }

        // That's it! One call to render everything.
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
    AppLoop::new("Lumina - Hello")
        .size(800, 600)
        .run(HelloApp)
        .expect("event loop failed");
}
