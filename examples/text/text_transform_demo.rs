//! Text transform demonstration.
//!
//! This example showcases Lumina's text transform capabilities including:
//! - Italic/skew transforms (synthetic italics without italic fonts)
//! - Rotation transforms
//! - Scale transforms
//! - Animated transforms
//!
//! Uses the high-level `Renderer` API with `renderer.text()...queue()` for all text.
//!
//! Controls:
//! - Q/Escape: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::backend::RenderError;
use lumina::{Color, Quad, Renderer};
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
    section_bg: Color,
    border: Color,
    title: Color,
    label: Color,
    text: Color,
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::srgba(0.05, 0.05, 0.07, 1.0),
            section_bg: Color::srgba(0.12, 0.12, 0.15, 1.0),
            border: Color::srgba(0.25, 0.25, 0.3, 1.0),
            title: Color::WHITE,
            label: Color::srgba(0.6, 0.6, 0.7, 1.0),
            text: Color::srgba(0.9, 0.9, 1.0, 1.0),
        }
    }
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

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };

        let (width, _height) = renderer.size();
        let time = self.start_time.elapsed().as_secs_f32();
        let theme = Theme::dark();

        // Layout constants
        let padding = 30.0;
        let section_gap = 16.0;
        let inner_pad = 20.0;
        let content_w = width - padding * 2.0;

        // Section positions (calculated once)
        let title_y = padding;
        let s1_y = padding + 50.0 + section_gap;
        let s2_y = s1_y + 90.0 + section_gap;
        let s3_y = s2_y + 90.0 + section_gap;
        let s4_y = s3_y + 110.0 + section_gap;
        let s5_y = s4_y + 80.0 + section_gap;

        // Build section quads directly (like styled_text_demo)
        let section_quad = |y: f32, h: f32| {
            Quad::new()
                .at(padding, y)
                .size(content_w, h)
                .color(theme.section_bg)
                .corner_radius(12.0)
                .border(1.0, theme.border)
        };

        let quads = vec![
            section_quad(s1_y, 90.0),
            section_quad(s2_y, 90.0),
            section_quad(s3_y, 110.0),
            section_quad(s4_y, 80.0),
            section_quad(s5_y, 180.0),
        ];

        // ========================================
        // Title
        // ========================================
        renderer
            .text("Text Transform Demo")
            .at(padding, title_y)
            .size(36.0)
            .color(theme.title)
            .queue();

        // ========================================
        // Section 1: Italic/Skew
        // ========================================
        let sx = padding + inner_pad;
        let sy = s1_y + inner_pad;

        renderer
            .text("Italic/Skew:")
            .at(sx, sy)
            .size(13.0)
            .color(theme.label)
            .queue();

        let row_y = sy + 28.0;
        let samples = [
            ("Normal", 0.0, 0.0),
            ("Light Italic", -0.15, 120.0),
            ("Medium", -0.25, 280.0),
            ("Heavy", -0.4, 400.0),
            ("Reverse", 0.3, 500.0),
        ];

        for (text, skew, offset) in samples {
            let mut builder = renderer.text(text).at(sx + offset, row_y).size(22.0);

            if skew == 0.0 {
                builder = builder.color(theme.text);
            } else if skew > 0.0 {
                builder = builder.color(Color::srgba(1.0, 0.7, 0.5, 1.0)).italic(skew);
            } else {
                builder = builder.color(theme.text).italic(skew);
            }
            builder.queue();
        }

        // ========================================
        // Section 2: Scale
        // ========================================
        let sy = s2_y + inner_pad;

        renderer
            .text("Scale:")
            .at(sx, sy)
            .size(13.0)
            .color(theme.label)
            .queue();

        let row_y = sy + 28.0;
        let scale_samples = [
            ("Condensed", 0.7, 1.0, 0.0),
            ("Extended", 1.4, 1.0, 140.0),
            ("Tall", 1.0, 1.4, 320.0),
            ("Squished", 1.0, 0.6, 420.0),
        ];

        for (text, scale_x, scale_y, offset) in scale_samples {
            renderer
                .text(text)
                .at(sx + offset, row_y)
                .size(22.0)
                .color(theme.text)
                .scale(scale_x, scale_y)
                .queue();
        }

        // Combo: condensed + italic
        renderer
            .text("Italic Condensed")
            .at(sx + 550.0, row_y)
            .size(22.0)
            .color(Color::srgba(0.5, 1.0, 0.7, 1.0))
            .italic(-0.2)
            .scale(0.75, 1.0)
            .queue();

        // ========================================
        // Section 3: Rotation
        // ========================================
        let sy = s3_y + inner_pad;

        renderer
            .text("Rotation:")
            .at(sx, sy)
            .size(13.0)
            .color(theme.label)
            .queue();

        let angles: [(&str, f32); 5] = [
            ("-15°", -15.0),
            ("-5°", -5.0),
            ("+5°", 5.0),
            ("+15°", 15.0),
            ("+30°", 30.0),
        ];
        for (i, (label, angle)) in angles.iter().enumerate() {
            renderer
                .text(label)
                .at(sx + 20.0 + i as f32 * 130.0, sy + 50.0)
                .size(20.0)
                .color(theme.text)
                .rotation(angle.to_radians())
                .queue();
        }

        // ========================================
        // Section 4: Animated
        // ========================================
        let sy = s4_y + inner_pad;

        renderer
            .text("Animated:")
            .at(sx, sy)
            .size(13.0)
            .color(theme.label)
            .queue();

        // Oscillating skew
        let skew = (time * 2.0).sin() * 0.3;
        renderer
            .text("Wavering")
            .at(sx, sy + 28.0)
            .size(26.0)
            .color(Color::srgba(1.0, 0.8, 0.4, 1.0))
            .italic(skew)
            .queue();

        // Pulsing scale
        let scale = 1.0 + (time * 3.0).sin() * 0.2;
        renderer
            .text("Pulsing")
            .at(sx + 170.0, sy + 28.0)
            .size(26.0)
            .color(Color::srgba(0.4, 0.8, 1.0, 1.0))
            .scale(scale, scale)
            .queue();

        // Gentle rotation (back and forth)
        renderer
            .text("Rocking")
            .at(sx + 350.0, sy + 28.0)
            .size(26.0)
            .color(Color::srgba(1.0, 0.5, 0.8, 1.0))
            .rotation((time * 1.5).sin() * 0.15)
            .queue();

        // Combined
        renderer
            .text("Combined!")
            .at(sx + 530.0, sy + 28.0)
            .size(26.0)
            .color(Color::srgba(0.6, 1.0, 0.6, 1.0))
            .italic((time * 1.5).sin() * 0.2)
            .scale(
                1.0 + (time * 2.0).cos() * 0.15,
                1.0 + (time * 2.0).cos() * 0.15,
            )
            .rotation((time * 0.3).sin() * 0.1)
            .queue();

        // ========================================
        // Section 5: Menu Preview
        // ========================================
        let sy = s5_y + inner_pad;

        renderer
            .text("Stylized Menu Preview:")
            .at(sx, sy)
            .size(13.0)
            .color(theme.label)
            .queue();

        let menu = ["NEW GAME", "CONTINUE", "OPTIONS", "EXIT"];
        let selected = ((time * 0.5) as usize) % menu.len();

        for (i, item) in menu.iter().enumerate() {
            let y = sy + 28.0 + i as f32 * 36.0;

            if i == selected {
                renderer
                    .text(item)
                    .at(sx + 40.0, y)
                    .size(24.0)
                    .color(Color::srgba(1.0, 0.2, 0.3, 1.0))
                    .queue();
            } else {
                let fade =
                    0.4 + 0.1 * (1.0 - (i as f32 - selected as f32).abs() / menu.len() as f32);
                renderer
                    .text(item)
                    .at(sx + 40.0, y)
                    .size(24.0)
                    .color(Color::srgba(0.8, 0.8, 0.9, fade))
                    .italic(-0.35)
                    .queue();
            }
        }

        // Footer
        renderer
            .text("Press Q or Escape to quit")
            .at(padding, s5_y + 180.0 + section_gap)
            .size(12.0)
            .color(Color::srgba(0.4, 0.4, 0.5, 1.0))
            .queue();

        // ========================================
        // Render
        // ========================================
        let clear_color = wgpu::Color {
            r: theme.bg.r as f64,
            g: theme.bg.g as f64,
            b: theme.bg.b as f64,
            a: 1.0,
        };

        renderer.frame(clear_color, time)?.quads(&quads).present()?;

        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Text Transform Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(900, 700));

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

        println!("Lumina Text Transform Demo");
        println!("==========================");
        println!("Showcasing italic, scale, rotation, and animated text transforms");
        println!("Press Q or Escape to quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // Let renderer handle resize and scale factor
        if let Some(renderer) = &mut self.renderer {
            renderer.handle_window_event(&event);
        }

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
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
