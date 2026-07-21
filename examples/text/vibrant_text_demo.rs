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

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{Color, Quad, VibrantTextConfig};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

/// Static demo — no per-frame animation, so the runner renders once and
/// then idles until an event arrives.
struct VibrantTextApp;

impl App for VibrantTextApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        // Enable vibrant text support (compiles the VibrantText pipeline)
        renderer.enable_vibrant_text()?;

        println!("Vibrant Text Demo");
        println!("Press Q or Escape to quit");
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
        let width = frame.width;
        let height = frame.height;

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
                    .color(Color::srgb(luminance, luminance, luminance)),
            );
        }

        // Colored sections for testing vibrant text on different backgrounds
        quads.push(
            Quad::new()
                .at(width * 0.25, height * 0.6)
                .size(width * 0.2, height * 0.3)
                .color(Color::srgb(0.2, 0.4, 0.8)),
        );
        quads.push(
            Quad::new()
                .at(width * 0.55, height * 0.6)
                .size(width * 0.2, height * 0.3)
                .color(Color::srgb(0.8, 0.6, 0.2)),
        );

        // Queue text using the high-level API
        // Normal text for comparison
        frame
            .renderer
            .text("Normal Text (White)")
            .at(20.0, 30.0)
            .size(28.0)
            .color(Color::WHITE)
            .queue();

        // Vibrant text with auto settings
        frame
            .renderer
            .text("Vibrant Auto - Adapts to background!")
            .at(20.0, 80.0)
            .size(28.0)
            .vibrant_auto()
            .queue();

        // Custom vibrant text - blue tint
        frame
            .renderer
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
            frame
                .renderer
                .text(&format!("#{}", i + 1))
                .at(x, 200.0)
                .size(20.0)
                .vibrant_auto()
                .queue();
        }

        // Explanation
        frame
            .renderer
            .text("Vibrant text adapts color based on backdrop luminance")
            .at(20.0, 250.0)
            .size(16.0)
            .vibrant_auto()
            .queue();

        // Text on colored backgrounds
        frame
            .renderer
            .text("On Blue")
            .at(width * 0.25 + 20.0, height * 0.7)
            .size(18.0)
            .vibrant_auto()
            .queue();

        frame
            .renderer
            .text("On Orange")
            .at(width * 0.55 + 20.0, height * 0.7)
            .size(18.0)
            .vibrant_auto()
            .queue();

        // Render
        frame
            .renderer
            .frame(
                wgpu::Color {
                    r: 0.3,
                    g: 0.3,
                    b: 0.35,
                    a: 1.0,
                },
                0.0,
            )?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Vibrant Text Demo")
        .size(900, 600)
        .run(VibrantTextApp)
        .expect("event loop failed");
}
