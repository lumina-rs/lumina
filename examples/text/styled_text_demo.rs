//! Styled text rendering demonstration.
//!
//! This example demonstrates Lumina's stylized text capabilities using the
//! high-level Renderer API:
//! - Text outlines/strokes
//! - Drop shadows (hard and blurred)
//! - True italic (font typeface) vs faux italic (geometric skew)
//! - Rotation transforms
//! - Non-uniform scale (condensed, extended, tall, squished)
//! - Animated transforms (pulsing scale, rocking rotation, combined)
//! - Linear gradients on backgrounds
//! - SDF text (resolution-independent, sharp at any scale) via `.scalable()`
//!
//! Controls:
//! - Q/Escape: Quit
//!
//! Run with SDF text:
//! ```
//! cargo run --example styled_text_demo --features text-sdf
//! ```

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::RenderError;
use lumina::{Color, Quad, Renderer};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

/// Application state.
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

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };

        let (width, height) = renderer.size();
        let time = self.start_time.elapsed().as_secs_f32();

        // Create background panels with gradients
        let bg_quads = vec![
            // Main background with gradient
            Quad::new()
                .at(40.0, 40.0)
                .size(width - 80.0, height - 80.0)
                .gradient(
                    Color::srgba(0.1, 0.1, 0.2, 1.0),
                    Color::srgba(0.2, 0.15, 0.25, 1.0),
                )
                .gradient_angle_degrees(std::f32::consts::FRAC_PI_2)
                .corner_radius(16.0)
                .border(2.0, Color::srgba(0.3, 0.3, 0.4, 1.0))
                .shadow(20.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [4.0, 4.0]),
            // Accent bar with horizontal gradient
            Quad::new()
                .at(60.0, 60.0)
                .size(width - 120.0, 6.0)
                .gradient(
                    Color::srgba(0.4, 0.6, 1.0, 1.0),
                    Color::srgba(1.0, 0.4, 0.6, 1.0),
                )
                .gradient_angle_degrees(0.0)
                .corner_radius(3.0),
            // SDF section divider (if SDF enabled)
            #[cfg(feature = "text-sdf")]
            Quad::new()
                .at(width / 2.0 - 1.0, 80.0)
                .size(2.0, height - 180.0)
                .color(Color::srgba(0.3, 0.3, 0.4, 0.5)),
            // Animated accent with diagonal gradient
            Quad::new()
                .at(60.0, height - 100.0)
                .size(200.0, 40.0)
                .gradient(
                    Color::srgba(0.2, 0.8, 0.4, 0.8),
                    Color::srgba(0.8, 0.4, 0.2, 0.8),
                )
                .gradient_angle_degrees(time * 0.5)
                .corner_radius(8.0)
                .skew(-0.15),
        ];

        // Queue styled text via high-level API
        // Section header
        #[cfg(feature = "text-sdf")]
        let raster_label = "RASTER TEXT";
        #[cfg(not(feature = "text-sdf"))]
        let raster_label = "STYLED TEXT";

        // Title with outline and shadow
        renderer
            .text(raster_label)
            .at(80.0, 90.0)
            .size(32.0)
            .color(Color::WHITE)
            .outline([0.1, 0.1, 0.3, 1.0], 2.0)
            .shadow([0.0, 0.0, 0.0, 0.6], [3.0, 3.0])
            .italic(-0.15)
            .queue();

        // Subtitle with just outline
        renderer
            .text("Outlines & Shadows")
            .at(80.0, 140.0)
            .size(20.0)
            .color(Color::srgba(0.8, 0.9, 1.0, 1.0))
            .outline([0.2, 0.3, 0.5, 0.8], 1.0)
            .queue();

        // Example: Text with heavy shadow
        renderer
            .text("Heavy Shadow")
            .at(80.0, 190.0)
            .size(24.0)
            .color(Color::srgba(1.0, 0.9, 0.7, 1.0))
            .shadow_blur([0.0, 0.0, 0.0, 0.8], [4.0, 4.0], 2.0)
            .queue();

        // Example: Bold outline text
        renderer
            .text("BOLD OUTLINE")
            .at(80.0, 240.0)
            .size(26.0)
            .color(Color::srgba(0.2, 0.2, 0.3, 1.0))
            .outline([1.0, 0.8, 0.2, 1.0], 2.5)
            .queue();

        // Example: Rotated text
        renderer
            .text("Slightly Rotated")
            .at(80.0, 300.0)
            .size(18.0)
            .color(Color::srgba(0.7, 0.9, 1.0, 1.0))
            .outline([0.3, 0.5, 0.7, 0.6], 1.0)
            .rotation(-0.1)
            .queue();

        // True italic vs geometric skew comparison
        renderer
            .text("True Italic via font typeface")
            .at(80.0, 340.0)
            .size(20.0)
            .color(Color::srgba(0.7, 0.95, 0.8, 1.0))
            .font_style(lumina::FontStyle::Italic)
            .queue();

        renderer
            .text("Faux Italic via geometric skew")
            .at(80.0, 370.0)
            .size(20.0)
            .color(Color::srgba(0.95, 0.8, 0.7, 1.0))
            .italic(-0.2)
            .queue();

        renderer
            .text("Normal upright for comparison")
            .at(80.0, 400.0)
            .size(20.0)
            .color(Color::srgba(0.7, 0.8, 0.9, 1.0))
            .queue();

        renderer
            .text("Bold + True Italic")
            .at(80.0, 430.0)
            .size(20.0)
            .color(Color::srgba(0.8, 0.85, 1.0, 1.0))
            .font_weight(700)
            .font_style(lumina::FontStyle::Italic)
            .queue();

        // Letter spacing examples
        renderer
            .text("TIGHT HEADING")
            .at(80.0, 480.0)
            .size(22.0)
            .color(Color::srgba(0.9, 0.75, 0.5, 1.0))
            .outline([0.0, 0.0, 0.0, 0.6], 1.0)
            .letter_spacing(-1.0)
            .queue();

        renderer
            .text("WIDE HEADING")
            .at(80.0, 520.0)
            .size(22.0)
            .color(Color::srgba(0.5, 0.85, 0.9, 1.0))
            .outline([0.0, 0.0, 0.0, 0.6], 1.0)
            .letter_spacing(4.0)
            .queue();

        // Animated text with cycling hue
        let hue = (time * 0.3).sin() * 0.5 + 0.5;
        let (r, g, b) = hsv_to_rgb(hue, 0.8, 1.0);

        renderer
            .text("Animated Style")
            .at(80.0, 570.0)
            .size(28.0)
            .color(Color::srgba(r, g, b, 1.0))
            .outline([0.0, 0.0, 0.0, 0.9], 1.5)
            .shadow([0.0, 0.0, 0.0, 0.5], [2.0, 2.0])
            .italic((time * 2.0).sin() * 0.1)
            .queue();

        // Non-uniform scale: glyphs are transformed geometrically, so no
        // re-rasterization happens per variant.
        renderer
            .text("Scale transforms")
            .at(80.0, 630.0)
            .size(14.0)
            .color(Color::srgba(0.6, 0.6, 0.7, 1.0))
            .queue();

        let scale_samples = [
            ("Condensed", 0.7, 1.0, 80.0),
            ("Extended", 1.4, 1.0, 185.0),
            ("Tall", 1.0, 1.3, 330.0),
            ("Squished", 1.0, 0.6, 400.0),
        ];
        for (text, scale_x, scale_y, x) in scale_samples {
            renderer
                .text(text)
                .at(x, 655.0)
                .size(20.0)
                .color(Color::srgba(0.9, 0.9, 1.0, 1.0))
                .scale(scale_x, scale_y)
                .queue();
        }

        // Animated transforms: skew, scale, and rotation all compose.
        let pulse = 1.0 + (time * 3.0).sin() * 0.2;
        renderer
            .text("Pulsing")
            .at(80.0, 700.0)
            .size(22.0)
            .color(Color::srgba(0.4, 0.8, 1.0, 1.0))
            .scale(pulse, pulse)
            .queue();

        renderer
            .text("Rocking")
            .at(210.0, 700.0)
            .size(22.0)
            .color(Color::srgba(1.0, 0.5, 0.8, 1.0))
            .rotation((time * 1.5).sin() * 0.15)
            .queue();

        let combo = 1.0 + (time * 2.0).cos() * 0.15;
        renderer
            .text("Combined!")
            .at(350.0, 700.0)
            .size(22.0)
            .color(Color::srgba(0.6, 1.0, 0.6, 1.0))
            .italic((time * 1.5).sin() * 0.2)
            .scale(combo, combo)
            .rotation((time * 0.3).sin() * 0.1)
            .queue();

        // Stats line
        let stats_text = format!("Time: {:.1}s", time);
        renderer
            .text(&stats_text)
            .at(width - 180.0, height - 80.0)
            .size(14.0)
            .color(Color::srgba(0.5, 0.5, 0.6, 1.0))
            .queue();

        // SDF text section (feature-gated)
        #[cfg(feature = "text-sdf")]
        Self::queue_sdf_text(renderer, time, width);

        // Render frame
        let clear_color = wgpu::Color {
            r: 0.05,
            g: 0.05,
            b: 0.08,
            a: 1.0,
        };

        renderer
            .frame(clear_color, time)?
            .quads(&bg_quads)
            .present()?;

        Ok(())
    }

    #[cfg(feature = "text-sdf")]
    fn queue_sdf_text(renderer: &mut Renderer<'static>, time: f32, width: f32) {
        let x_offset = width / 2.0 + 40.0;

        // SDF section title
        renderer
            .text("SDF TEXT")
            .at(x_offset, 90.0)
            .size(32.0)
            .color(Color::WHITE)
            .outline([0.2, 0.4, 0.8, 1.0], 2.0)
            .shadow([0.0, 0.0, 0.0, 0.6], [2.0, 2.0])
            .scalable() // Use SDF rendering
            .queue();

        // Subtitle
        renderer
            .text("Resolution Independent")
            .at(x_offset, 140.0)
            .size(20.0)
            .color(Color::srgba(0.7, 0.8, 1.0, 1.0))
            .scalable()
            .queue();

        // Animated scaling text - demonstrates resolution independence
        let scale = 1.0 + (time * 1.5).sin() * 0.3; // 0.7 to 1.3

        renderer
            .text("Smooth Scaling")
            .at(x_offset, 190.0)
            .size(28.0)
            .color(Color::srgba(1.0, 0.9, 0.5, 1.0))
            .outline([0.0, 0.0, 0.0, 0.8], 1.5)
            .scale(scale, scale)
            .scalable()
            .queue();

        // Multiple sizes from same glyph cache
        let sizes = [16.0, 24.0, 36.0, 48.0];
        let y = 250.0;
        for (i, &size) in sizes.iter().enumerate() {
            let (r, g, b) = hsv_to_rgb(i as f32 * 0.15, 0.7, 1.0);
            renderer
                .text("Abc")
                .at(x_offset + i as f32 * 80.0, y)
                .size(size)
                .color(Color::srgba(r, g, b, 1.0))
                .scalable()
                .queue();
        }

        // Outline demonstration
        renderer
            .text("SDF Outline")
            .at(x_offset, 320.0)
            .size(32.0)
            .color(Color::srgba(0.1, 0.1, 0.2, 1.0))
            .outline([1.0, 0.6, 0.2, 1.0], 2.5)
            .scalable()
            .queue();

        // Shadow demonstration
        renderer
            .text("SDF Shadow")
            .at(x_offset, 370.0)
            .size(32.0)
            .color(Color::WHITE)
            .shadow([0.0, 0.0, 0.0, 0.7], [3.0, 3.0])
            .scalable()
            .queue();
    }
}

/// Convert HSV to RGB (h: 0-1, s: 0-1, v: 0-1)
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let c = v * s;
    let h_prime = h * 6.0;
    let x = c * (1.0 - ((h_prime % 2.0) - 1.0).abs());
    let m = v - c;

    let (r, g, b) = match h_prime as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Styled Text Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1000, 860));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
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

        println!("Lumina Styled Text Demo");
        #[cfg(feature = "text-sdf")]
        println!("Features: Raster Text (left) | SDF Text (right)");
        #[cfg(not(feature = "text-sdf"))]
        println!("Features: Outlines, Shadows, Transforms, Gradients");
        #[cfg(not(feature = "text-sdf"))]
        println!("Run with --features text-sdf for SDF text comparison");
        println!("Press Q or Escape to quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // Let renderer handle resize and scale factor
        if let Some(renderer) = &mut self.renderer {
            renderer.handle_window_event(&event);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed()
                    && let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key
                {
                    event_loop.exit();
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.render() {
                    eprintln!("Render error: {e}");
                }
                if let Some(ref window) = self.window {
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
    let event_loop = EventLoop::new().expect("Failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("Event loop error");
}
