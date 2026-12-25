//! Text rendering demonstration.
//!
//! Showcases Lumina's text engine across two switchable pages:
//! - Page 1 (`Typography`): wrapping, line height, tracking, font weights,
//!   and upright / italic / oblique font styles (static, zero idle redraws).
//! - Page 2 (`Effects & Transforms`): outlines, drop shadows, geometric skew
//!   vs true italic, non-uniform scale, animated transforms, and scalable glyphs
//!   when built with `--features text-sdf`.
//!
//! Controls:
//! - Tab / Right / Left: Switch between Typography and Effects pages
//! - Q / Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{Color, Quad, Renderer};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

#[derive(Clone, Copy, PartialEq, Eq)]
enum DemoPage {
    Typography,
    Effects,
}

struct TextDemo {
    page: DemoPage,
}

impl TextDemo {
    fn new() -> Self {
        Self {
            page: DemoPage::Typography,
        }
    }

    fn toggle_page(&mut self) {
        self.page = match self.page {
            DemoPage::Typography => DemoPage::Effects,
            DemoPage::Effects => DemoPage::Typography,
        };
    }
}

impl App for TextDemo {
    fn on_ready(&mut self, _renderer: &mut Renderer) -> Result<(), RenderError> {
        println!("Lumina Text Rendering Demo");
        println!("Press Tab to switch between Typography and Effects pages");
        println!("Press Q or Escape to quit");
        Ok(())
    }

    fn is_animating(&self) -> bool {
        self.page == DemoPage::Effects
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state.is_pressed()
        {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => cx.exit(),
                PhysicalKey::Code(KeyCode::Tab | KeyCode::ArrowRight | KeyCode::ArrowLeft) => {
                    self.toggle_page();
                    cx.request_frame();
                }
                _ => {}
            }
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let width = frame.width;
        let height = frame.height;
        let time = frame.time;
        let renderer = &mut *frame.renderer;

        let bg_quads = match self.page {
            DemoPage::Typography => {
                render_typography_page(renderer, width, height);
                vec![
                    Quad::new()
                        .at(40.0, 40.0)
                        .size(width - 80.0, height - 80.0)
                        .color(Color::srgba(0.15, 0.15, 0.2, 1.0))
                        .corner_radii([16.0; 4])
                        .border(2.0, Color::srgba(0.3, 0.3, 0.4, 1.0))
                        .shadow(20.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [4.0, 4.0]),
                    Quad::new()
                        .at(60.0, 60.0)
                        .size(width - 120.0, 6.0)
                        .color(Color::srgba(0.4, 0.6, 1.0, 1.0))
                        .corner_radii([3.0; 4]),
                ]
            }
            DemoPage::Effects => render_effects_page(renderer, width, height, time),
        };

        let clear_color = wgpu::Color {
            r: 0.05,
            g: 0.05,
            b: 0.08,
            a: 1.0,
        };

        frame
            .renderer
            .frame(clear_color, time)?
            .quads(&bg_quads)
            .present()?;

        Ok(())
    }
}

fn render_typography_page(renderer: &mut Renderer, width: f32, height: f32) {
    let text_width = width - 160.0;
    let compositor = renderer.compositor_mut();

    compositor
        .text("Lumina Text Rendering")
        .at(80.0, 90.0)
        .size(48.0)
        .max_width(text_width)
        .color(Color::WHITE)
        .queue();

    compositor
        .text("GPU-accelerated text shaping, weights, tracking, and styles")
        .at(80.0, 150.0)
        .size(20.0)
        .max_width(text_width)
        .color(Color::srgba(0.7, 0.7, 0.8, 1.0))
        .queue();

    let body_text = "Lumina uses a GPU texture atlas to cache rasterized glyphs.\n\
        This enables efficient rendering of thousands of characters\n\
        in a single draw call using instanced rendering.\n\n\
        Features:\n\
        - Native text shaping and line wrapping\n\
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

    // Font style comparison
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

    compositor
        .text("Page 1/2: Typography  |  Tab: Effects & Transforms  |  Q/Esc: Quit")
        .at(80.0, height - 80.0)
        .size(14.0)
        .max_width(text_width)
        .color(Color::srgba(0.65, 0.7, 0.8, 1.0))
        .queue();
}

fn render_effects_page(renderer: &mut Renderer, width: f32, height: f32, time: f64) -> Vec<Quad> {
    let bg_quads = vec![
        Quad::new()
            .at(40.0, 40.0)
            .size(width - 80.0, height - 80.0)
            .gradient(
                Color::srgba(0.1, 0.1, 0.2, 1.0),
                Color::srgba(0.2, 0.15, 0.25, 1.0),
            )
            .gradient_angle_degrees(90.0)
            .corner_radius(16.0)
            .border(2.0, Color::srgba(0.3, 0.3, 0.4, 1.0))
            .shadow(20.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [4.0, 4.0]),
        Quad::new()
            .at(60.0, 60.0)
            .size(width - 120.0, 6.0)
            .gradient(
                Color::srgba(0.4, 0.6, 1.0, 1.0),
                Color::srgba(1.0, 0.4, 0.6, 1.0),
            )
            .gradient_angle_degrees(0.0)
            .corner_radius(3.0),
        Quad::new()
            .at(width / 2.0 - 1.0, 80.0)
            .size(2.0, height - 180.0)
            .color(Color::srgba(0.3, 0.3, 0.4, 0.5)),
        Quad::new()
            .at(60.0, height - 105.0)
            .size(200.0, 36.0)
            .gradient(
                Color::srgba(0.2, 0.8, 0.4, 0.8),
                Color::srgba(0.8, 0.4, 0.2, 0.8),
            )
            .gradient_angle_degrees((time * 30.0).rem_euclid(360.0) as f32)
            .corner_radius(8.0)
            .skew(-0.15),
    ];

    #[cfg(feature = "text-sdf")]
    let raster_label = "RASTER TEXT";
    #[cfg(not(feature = "text-sdf"))]
    let raster_label = "STYLED TEXT";

    renderer
        .text(raster_label)
        .at(80.0, 90.0)
        .size(32.0)
        .color(Color::WHITE)
        .outline([0.1, 0.1, 0.3, 1.0], 2.0)
        .shadow([0.0, 0.0, 0.0, 0.6], [3.0, 3.0])
        .italic(-0.15)
        .queue();

    renderer
        .text("Outlines & Shadows")
        .at(80.0, 140.0)
        .size(20.0)
        .color(Color::srgba(0.8, 0.9, 1.0, 1.0))
        .outline([0.2, 0.3, 0.5, 0.8], 1.0)
        .queue();

    renderer
        .text("Heavy Shadow")
        .at(80.0, 190.0)
        .size(24.0)
        .color(Color::srgba(1.0, 0.9, 0.7, 1.0))
        .shadow_blur([0.0, 0.0, 0.0, 0.8], [4.0, 4.0], 2.0)
        .queue();

    renderer
        .text("BOLD OUTLINE")
        .at(80.0, 240.0)
        .size(26.0)
        .color(Color::srgba(0.2, 0.2, 0.3, 1.0))
        .outline([1.0, 0.8, 0.2, 1.0], 2.5)
        .queue();

    renderer
        .text("Slightly Rotated")
        .at(80.0, 300.0)
        .size(18.0)
        .color(Color::srgba(0.7, 0.9, 1.0, 1.0))
        .outline([0.3, 0.5, 0.7, 0.6], 1.0)
        .rotation(-0.1)
        .queue();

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

    let hue = (time * 0.3).sin() as f32 * 0.5 + 0.5;
    let (r, g, b) = hsv_to_rgb(hue, 0.8, 1.0);

    renderer
        .text("Animated Style")
        .at(80.0, 570.0)
        .size(28.0)
        .color(Color::srgba(r, g, b, 1.0))
        .outline([0.0, 0.0, 0.0, 0.9], 1.5)
        .shadow([0.0, 0.0, 0.0, 0.5], [2.0, 2.0])
        .italic((time * 2.0).sin() as f32 * 0.1)
        .queue();

    renderer
        .text("Scale transforms")
        .at(80.0, 630.0)
        .size(14.0)
        .color(Color::srgba(0.6, 0.6, 0.7, 1.0))
        .queue();

    let scale_samples = [
        ("Condensed", 0.7, 1.0, 80.0),
        ("Extended", 1.4, 1.0, 175.0),
        ("Tall", 1.0, 1.3, 305.0),
        ("Squished", 1.0, 0.6, 365.0),
    ];
    for (text, scale_x, scale_y, x) in scale_samples {
        renderer
            .text(text)
            .at(x, 655.0)
            .size(18.0)
            .color(Color::srgba(0.9, 0.9, 1.0, 1.0))
            .scale(scale_x, scale_y)
            .queue();
    }

    let pulse = 1.0 + (time * 3.0).sin() as f32 * 0.2;
    renderer
        .text("Pulsing")
        .at(80.0, 700.0)
        .size(20.0)
        .color(Color::srgba(0.4, 0.8, 1.0, 1.0))
        .scale(pulse, pulse)
        .queue();

    renderer
        .text("Rocking")
        .at(200.0, 700.0)
        .size(20.0)
        .color(Color::srgba(1.0, 0.5, 0.8, 1.0))
        .rotation((time * 1.5).sin() as f32 * 0.15)
        .queue();

    let combo = 1.0 + (time * 2.0).cos() as f32 * 0.15;
    renderer
        .text("Combined!")
        .at(325.0, 700.0)
        .size(20.0)
        .color(Color::srgba(0.6, 1.0, 0.6, 1.0))
        .italic((time * 1.5).sin() as f32 * 0.2)
        .scale(combo, combo)
        .rotation((time * 0.3).sin() as f32 * 0.1)
        .queue();

    renderer
        .text("Page 2/2: Effects & Transforms  |  Tab: Typography  |  Q/Esc: Quit")
        .at(width - 510.0, height - 80.0)
        .size(14.0)
        .color(Color::srgba(0.65, 0.7, 0.8, 1.0))
        .queue();

    #[cfg(feature = "text-sdf")]
    queue_sdf_text(renderer, time, width);
    #[cfg(not(feature = "text-sdf"))]
    queue_sdf_disabled_note(renderer, width);

    bg_quads
}

#[cfg(feature = "text-sdf")]
fn queue_sdf_text(renderer: &mut Renderer, time: f64, width: f32) {
    let x_offset = width / 2.0 + 36.0;

    renderer
        .text("SCALABLE VECTOR TEXT")
        .at(x_offset, 90.0)
        .size(28.0)
        .color(Color::WHITE)
        .outline([0.2, 0.4, 0.8, 1.0], 2.0)
        .shadow([0.0, 0.0, 0.0, 0.6], [2.0, 2.0])
        .scalable()
        .queue();

    renderer
        .text("Resolution Independent")
        .at(x_offset, 140.0)
        .size(20.0)
        .color(Color::srgba(0.7, 0.8, 1.0, 1.0))
        .scalable()
        .queue();

    let scale = 1.0 + (time * 1.5).sin() as f32 * 0.3;
    renderer
        .text("Smooth Scaling")
        .at(x_offset, 190.0)
        .size(26.0)
        .color(Color::srgba(1.0, 0.9, 0.5, 1.0))
        .outline([0.0, 0.0, 0.0, 0.8], 1.5)
        .scale(scale, scale)
        .scalable()
        .queue();

    let sizes = [16.0, 24.0, 36.0, 48.0];
    for (i, &size) in sizes.iter().enumerate() {
        let (r, g, b) = hsv_to_rgb(i as f32 * 0.15, 0.7, 1.0);
        renderer
            .text("Abc")
            .at(x_offset + i as f32 * 80.0, 250.0)
            .size(size)
            .color(Color::srgba(r, g, b, 1.0))
            .scalable()
            .queue();
    }

    renderer
        .text("Crisp Outline")
        .at(x_offset, 320.0)
        .size(32.0)
        .color(Color::srgba(0.1, 0.1, 0.2, 1.0))
        .outline([1.0, 0.6, 0.2, 1.0], 2.5)
        .scalable()
        .queue();

    renderer
        .text("Soft Drop Shadow")
        .at(x_offset, 370.0)
        .size(32.0)
        .color(Color::WHITE)
        .shadow([0.0, 0.0, 0.0, 0.7], [3.0, 3.0])
        .scalable()
        .queue();
}

#[cfg(not(feature = "text-sdf"))]
fn queue_sdf_disabled_note(renderer: &mut Renderer, width: f32) {
    let x_offset = width / 2.0 + 36.0;
    let col_width = (width / 2.0 - 96.0).max(160.0);

    renderer
        .text("Scalable Vector Text")
        .at(x_offset, 90.0)
        .size(24.0)
        .color(Color::srgba(0.75, 0.8, 0.9, 1.0))
        .max_width(col_width)
        .queue();

    renderer
        .text(
            "Enable the optional scalable text feature at build time to compare \
             resolution-independent outlines, shadows, and smooth scale animations side by side.",
        )
        .at(x_offset, 140.0)
        .size(16.0)
        .line_height(24.0)
        .max_width(col_width)
        .color(Color::srgba(0.65, 0.7, 0.8, 1.0))
        .queue();
}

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
        .size(960, 880)
        .run(TextDemo::new())
        .expect("Event loop error");
}
