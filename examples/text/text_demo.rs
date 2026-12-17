//! Text rendering demonstration.
//!
//! This example demonstrates Lumina's high-level text API using the
//! `compositor.text().at().queue()` pattern: wrapping, line height,
//! letter spacing, and font weights and styles.
//!
//! For resolution-independent (SDF) text under animated sizes, see
//! `scalable_text_demo` and `styled_text_demo --features text-sdf`.
//!
//! Controls:
//! - Q/Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{Color, Quad, Renderer};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

/// Application state.
struct TextDemo {
    frame_time_ms: f64,
}

impl TextDemo {
    fn new() -> Self {
        Self { frame_time_ms: 0.0 }
    }
}

impl App for TextDemo {
    fn on_ready(&mut self, _renderer: &mut Renderer) -> Result<(), RenderError> {
        println!("Lumina Text Rendering Demo");
        println!("Press Q or Escape to quit");
        Ok(())
    }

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
        let dt_ms = f64::from(frame.dt) * 1000.0;
        if dt_ms > 0.0 && dt_ms < 250.0 {
            self.frame_time_ms = if self.frame_time_ms == 0.0 {
                dt_ms
            } else {
                self.frame_time_ms * 0.9 + dt_ms * 0.1
            };
        }

        let (width, height) = (frame.width, frame.height);
        let time = frame.time;
        let compositor = frame.renderer.compositor_mut();

        // Create background panels
        let bg_instances = vec![
            // Main background panel
            Quad::new()
                .at(40.0, 40.0)
                .size(width - 80.0, height - 80.0)
                .color(Color::srgba(0.15, 0.15, 0.2, 1.0))
                .corner_radii([16.0; 4])
                .border(2.0, Color::srgba(0.3, 0.3, 0.4, 1.0))
                .shadow(20.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [4.0, 4.0]),
            // Accent bar
            Quad::new()
                .at(60.0, 60.0)
                .size(width - 120.0, 6.0)
                .color(Color::srgba(0.4, 0.6, 1.0, 1.0))
                .corner_radii([3.0; 4]),
        ];

        // Queue text using the high-level API
        let text_width = width - 160.0;

        // Title
        compositor
            .text("Lumina Text Rendering")
            .at(80.0, 90.0)
            .size(48.0)
            .max_width(text_width)
            .color(Color::WHITE)
            .queue();

        // Subtitle
        compositor
            .text("High-performance GPU-accelerated text with cosmic-text")
            .at(80.0, 150.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.7, 0.7, 0.8, 1.0))
            .queue();

        // Body text
        let body_text = "Lumina uses a GPU texture atlas to cache rasterized glyphs.\n\
            This enables efficient rendering of thousands of characters\n\
            in a single draw call using instanced rendering.\n\n\
            Features:\n\
            - Native text shaping via cosmic-text\n\
            - Per-glyph positioning for complex scripts\n\
            - Subpixel anti-aliasing";

        compositor
            .text(body_text)
            .at(80.0, 200.0)
            .size(18.0)
            .line_height(26.0)
            .max_width(text_width)
            .color(Color::srgba(0.85, 0.85, 0.9, 1.0))
            .queue();

        // Letter spacing comparison
        compositor
            .text("TIGHT TRACKING")
            .at(80.0, 440.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.7, 0.5, 1.0))
            .letter_spacing(-1.0)
            .queue();

        compositor
            .text("Default tracking")
            .at(80.0, 475.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.7, 0.8, 0.9, 1.0))
            .queue();

        compositor
            .text("L O O S E   T R A C K I N G")
            .at(80.0, 510.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.6, 0.9, 0.7, 1.0))
            .letter_spacing(3.0)
            .queue();

        compositor
            .text("Extra wide spacing for dramatic effect")
            .at(80.0, 545.0)
            .size(16.0)
            .max_width(text_width)
            .color(Color::srgba(0.8, 0.8, 0.6, 0.7))
            .letter_spacing(6.0)
            .queue();

        // Font weight comparison
        compositor
            .text("Thin weight (100)")
            .at(80.0, 590.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .font_weight(100)
            .queue();

        compositor
            .text("Light weight (300)")
            .at(80.0, 620.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .font_weight(300)
            .queue();

        compositor
            .text("Normal weight (400)")
            .at(80.0, 650.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .queue();

        compositor
            .text("SemiBold weight (600)")
            .at(80.0, 680.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .font_weight(600)
            .queue();

        compositor
            .text("Bold weight (700)")
            .at(80.0, 710.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .font_weight(700)
            .queue();

        compositor
            .text("Black weight (900)")
            .at(80.0, 740.0)
            .size(20.0)
            .max_width(text_width)
            .color(Color::srgba(0.9, 0.85, 0.95, 1.0))
            .font_weight(900)
            .queue();

        // Font style comparison (right column bounded by panel's inner right edge)
        let right_col_width = (width - 480.0 - 80.0).max(100.0);

        compositor
            .text("Normal style")
            .at(480.0, 590.0)
            .size(20.0)
            .max_width(right_col_width)
            .color(Color::srgba(0.85, 0.95, 0.9, 1.0))
            .queue();

        compositor
            .text("Italic style — true italic typeface")
            .at(480.0, 620.0)
            .size(20.0)
            .max_width(right_col_width)
            .color(Color::srgba(0.85, 0.95, 0.9, 1.0))
            .font_style(lumina::FontStyle::Italic)
            .queue();

        compositor
            .text("Oblique style — slanted variant")
            .at(480.0, 650.0)
            .size(20.0)
            .max_width(right_col_width)
            .color(Color::srgba(0.85, 0.95, 0.9, 1.0))
            .font_style(lumina::FontStyle::Oblique)
            .queue();

        compositor
            .text("Bold + Italic combined")
            .at(480.0, 680.0)
            .size(20.0)
            .max_width(right_col_width)
            .color(Color::srgba(0.85, 0.95, 0.9, 1.0))
            .font_weight(700)
            .font_style(lumina::FontStyle::Italic)
            .queue();

        // Animated frame-time readout and controls hint
        let animated_hue = (time * 0.5).sin() as f32 * 0.5 + 0.5;
        let animated_color = hsv_to_rgb(animated_hue, 0.7, 1.0);

        compositor
            .text(&format!("Frame time: {:.1}ms", self.frame_time_ms))
            .at(80.0, height - 80.0)
            .size(16.0)
            .color(Color::srgba(
                animated_color.0,
                animated_color.1,
                animated_color.2,
                1.0,
            ))
            .queue();

        compositor
            .text("Q/Esc: Quit")
            .at(width - 175.0, height - 80.0)
            .size(14.0)
            .color(Color::srgba(0.6, 0.6, 0.7, 1.0))
            .queue();

        let clear_color = wgpu::Color {
            r: 0.05,
            g: 0.05,
            b: 0.08,
            a: 1.0,
        };

        frame
            .renderer
            .frame(clear_color, time)?
            .quads(&bg_instances)
            .present()?;

        Ok(())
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

fn main() {
    AppLoop::new("Lumina Text Demo")
        .size(900, 880)
        .run(TextDemo::new())
        .expect("Event loop error");
}
