//! SVG rendering demo.
//!
//! Demonstrates loading and displaying SVG files as GPU textures via `resvg`.
//! Each mode shows a single SVG with various effects, sizes, and blend levels.
//!
//! Controls:
//! - 1-4: Switch demo mode
//! - Q/Escape: Quit

use std::sync::Arc;

use lumina::api::Color;
use lumina::backend::RenderError;
use lumina::{ImageFit, Quad, Renderer, TextureId};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// Embedded SVG content with explicit colors (no currentColor dependency)
const HEART_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#e74c3c"><path d="M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z"/></svg>"##;

const STAR_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#f1c40f"><polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"/></svg>"##;

const CIRCLE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><defs><linearGradient id="g" x1="0%" y1="0%" x2="100%" y2="100%"><stop offset="0%" style="stop-color:#3498db"/><stop offset="100%" style="stop-color:#9b59b6"/></linearGradient></defs><circle cx="50" cy="50" r="48" fill="url(#g)"/></svg>"##;

const LOGO_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 80"><rect width="200" height="80" rx="16" fill="#2c3e50"/><text x="100" y="50" text-anchor="middle" font-family="sans-serif" font-size="32" font-weight="bold" fill="#ecf0f1">LUMINA</text></svg>"##;

// ============================================================================
// Demo Mode
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DemoMode {
    Heart,
    Star,
    GradientCircle,
    Logo,
}

impl DemoMode {
    fn name(&self) -> &'static str {
        match self {
            Self::Heart => "Heart SVG (1)",
            Self::Star => "Star SVG (2)",
            Self::GradientCircle => "Gradient Circle (3)",
            Self::Logo => "Logo + ImageFit (4)",
        }
    }
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    demo_mode: DemoMode,
    // One texture per SVG
    heart: Option<TextureId>,
    star: Option<TextureId>,
    circle: Option<TextureId>,
    logo: Option<TextureId>,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            demo_mode: DemoMode::Heart,
            heart: None,
            star: None,
            circle: None,
            logo: None,
        }
    }

    fn load_svgs(&mut self) {
        let Some(ref mut renderer) = self.renderer else {
            return;
        };
        let scale = 2.0; // retina

        // Load each SVG at a good display size
        self.heart = renderer
            .load_svg_texture(HEART_SVG, 128, 128, scale, Some("Heart"))
            .and_then(|r| r.ok());
        self.star = renderer
            .load_svg_texture(STAR_SVG, 128, 128, scale, Some("Star"))
            .and_then(|r| r.ok());
        self.circle = renderer
            .load_svg_texture(CIRCLE_SVG, 128, 128, scale, Some("Gradient Circle"))
            .and_then(|r| r.ok());
        self.logo = renderer
            .load_svg_texture(LOGO_SVG, 200, 80, scale, Some("Logo"))
            .and_then(|r| r.ok());

        let loaded = [self.heart, self.star, self.circle, self.logo]
            .iter()
            .filter(|t| t.is_some())
            .count();
        println!("Loaded {loaded}/4 SVG textures");
    }

    /// Returns (texture_id, quads) for the current mode.
    fn build_mode(&self, _width: f32, _height: f32) -> (Option<TextureId>, Vec<Quad>) {
        match self.demo_mode {
            DemoMode::Heart => self.build_heart(),
            DemoMode::Star => self.build_star(),
            DemoMode::GradientCircle => self.build_circle(),
            DemoMode::Logo => self.build_logo(),
        }
    }

    fn build_heart(&self) -> (Option<TextureId>, Vec<Quad>) {
        let Some(tex) = self.heart else {
            return (None, vec![]);
        };
        let mut quads = Vec::new();

        // Large heart with shadow
        quads.push(
            Quad::new()
                .at(60.0, 60.0)
                .size(200.0, 200.0)
                .with_texture(tex, 1.0)
                .shadow(16.0, Color::from_linear_rgba(0.91, 0.30, 0.24, 0.4), [0.0, 8.0]),
        );

        // Row of hearts at decreasing blend levels
        let blend_levels = [1.0, 0.75, 0.5, 0.25, 0.1];
        for (i, &blend) in blend_levels.iter().enumerate() {
            quads.push(
                Quad::new()
                    .at(300.0 + i as f32 * 80.0, 80.0)
                    .size(64.0, 64.0)
                    .color(Color::from_linear_rgb(0.2, 0.2, 0.3)) // base color shows through
                    .with_texture(tex, blend)
                    .corner_radius(8.0),
            );
        }

        // Hearts at different sizes (all from same texture, GPU-scaled)
        let sizes = [16.0, 24.0, 32.0, 48.0, 64.0, 96.0];
        let mut x = 60.0;
        for size in sizes {
            quads.push(
                Quad::new()
                    .at(x, 300.0 + (96.0 - size) / 2.0)
                    .size(size, size)
                    .with_texture(tex, 1.0),
            );
            x += size + 20.0;
        }

        // Heart on colored card backgrounds
        let colors = [
            Color::from_linear_rgb(0.15, 0.15, 0.25),
            Color::from_linear_rgb(0.25, 0.15, 0.15),
            Color::from_linear_rgb(0.15, 0.25, 0.15),
        ];
        for (i, color) in colors.iter().enumerate() {
            let cx = 60.0 + i as f32 * 140.0;
            let cy = 430.0;
            // Card
            quads.push(
                Quad::new()
                    .at(cx, cy)
                    .size(120.0, 120.0)
                    .color(*color)
                    .corner_radius(16.0)
                    .border(1.0, Color::from_linear_rgba(1.0, 1.0, 1.0, 0.1))
                    .shadow(8.0, Color::from_linear_rgba(0.0, 0.0, 0.0, 0.3), [2.0, 4.0]),
            );
            // Heart centered in card
            quads.push(
                Quad::new()
                    .at(cx + 28.0, cy + 28.0)
                    .size(64.0, 64.0)
                    .with_texture(tex, 1.0)
                    .z(1.0),
            );
        }

        (Some(tex), quads)
    }

    fn build_star(&self) -> (Option<TextureId>, Vec<Quad>) {
        let Some(tex) = self.star else {
            return (None, vec![]);
        };
        let mut quads = Vec::new();

        // Large star with glow shadow
        quads.push(
            Quad::new()
                .at(60.0, 60.0)
                .size(200.0, 200.0)
                .with_texture(tex, 1.0)
                .shadow(24.0, Color::from_linear_rgba(0.95, 0.77, 0.06, 0.5), [0.0, 4.0]),
        );

        // Star grid (3x3) showing tiling via texture_scale
        for row in 0..3 {
            for col in 0..3 {
                let scale = (row * 3 + col + 1) as f32;
                quads.push(
                    Quad::new()
                        .at(320.0 + col as f32 * 130.0, 60.0 + row as f32 * 130.0)
                        .size(110.0, 110.0)
                        .with_texture(tex, 1.0)
                        .with_texture_scale(scale, scale)
                        .color(Color::from_linear_rgb(0.1, 0.1, 0.15))
                        .corner_radius(12.0)
                        .border(1.0, Color::from_linear_rgba(0.95, 0.77, 0.06, 0.2)),
                );
            }
        }

        // Star with circular clip
        quads.push(
            Quad::new()
                .at(60.0, 320.0)
                .size(128.0, 128.0)
                .with_texture(tex, 1.0)
                .corner_radius(64.0)
                .border(3.0, Color::from_linear_rgba(0.95, 0.77, 0.06, 0.6)),
        );

        // Star with heavy border
        quads.push(
            Quad::new()
                .at(220.0, 320.0)
                .size(128.0, 128.0)
                .with_texture(tex, 0.8)
                .color(Color::from_linear_rgb(0.05, 0.05, 0.1))
                .corner_radius(20.0)
                .border(4.0, Color::from_linear_rgba(1.0, 1.0, 1.0, 0.2))
                .shadow(12.0, Color::from_linear_rgba(0.0, 0.0, 0.0, 0.5), [4.0, 8.0]),
        );

        (Some(tex), quads)
    }

    fn build_circle(&self) -> (Option<TextureId>, Vec<Quad>) {
        let Some(tex) = self.circle else {
            return (None, vec![]);
        };
        let mut quads = Vec::new();

        // Large gradient circle
        quads.push(
            Quad::new()
                .at(60.0, 60.0)
                .size(256.0, 256.0)
                .with_texture(tex, 1.0)
                .corner_radius(128.0)
                .shadow(20.0, Color::from_linear_rgba(0.20, 0.35, 0.71, 0.5), [0.0, 8.0]),
        );

        // Row of circles at different sizes
        let sizes = [32.0, 48.0, 64.0, 96.0];
        let mut x = 360.0;
        for size in sizes {
            quads.push(
                Quad::new()
                    .at(x, 80.0 + (96.0 - size) / 2.0)
                    .size(size, size)
                    .with_texture(tex, 1.0)
                    .corner_radius(size / 2.0),
            );
            x += size + 24.0;
        }

        // Gradient circle blended over colored backgrounds
        let bg_colors = [
            Color::from_linear_rgb(0.8, 0.2, 0.2),
            Color::from_linear_rgb(0.2, 0.8, 0.2),
            Color::from_linear_rgb(0.2, 0.2, 0.8),
            Color::from_linear_rgb(0.8, 0.8, 0.2),
        ];
        for (i, bg) in bg_colors.iter().enumerate() {
            let cx = 60.0 + i as f32 * 160.0;
            // Card
            quads.push(
                Quad::new()
                    .at(cx, 360.0)
                    .size(140.0, 140.0)
                    .color(*bg)
                    .corner_radius(16.0),
            );
            // Circle overlay with 70% blend
            quads.push(
                Quad::new()
                    .at(cx + 22.0, 360.0 + 22.0)
                    .size(96.0, 96.0)
                    .with_texture(tex, 0.7)
                    .corner_radius(48.0)
                    .z(1.0),
            );
        }

        (Some(tex), quads)
    }

    fn build_logo(&self) -> (Option<TextureId>, Vec<Quad>) {
        let Some(tex) = self.logo else {
            return (None, vec![]);
        };
        let mut quads = Vec::new();

        // Large logo
        quads.push(
            Quad::new()
                .at(60.0, 60.0)
                .size(400.0, 160.0)
                .with_texture(tex, 1.0)
                .corner_radius(16.0)
                .shadow(16.0, Color::from_linear_rgba(0.0, 0.0, 0.0, 0.4), [0.0, 8.0]),
        );

        // ImageFit demonstration
        let fits = [
            (ImageFit::Cover, "Cover"),
            (ImageFit::Contain, "Contain"),
            (ImageFit::Fill, "Fill"),
            (ImageFit::ScaleDown, "ScaleDown"),
        ];

        for (i, (fit, _name)) in fits.iter().enumerate() {
            let x = 60.0 + i as f32 * 160.0;
            let y = 280.0;
            let view_w = 140.0;
            let view_h = 140.0;
            let tex_w = 200.0;
            let tex_h = 80.0;

            let transform = fit.compute_uv_transform(view_w, view_h, tex_w, tex_h);

            // Card background
            quads.push(
                Quad::new()
                    .at(x, y)
                    .size(view_w, view_h)
                    .color(Color::from_linear_rgb(0.15, 0.15, 0.18))
                    .corner_radius(12.0)
                    .border(1.0, Color::from_linear_rgba(1.0, 1.0, 1.0, 0.1)),
            );

            // Logo with fit transform
            quads.push(
                Quad::new()
                    .at(x, y)
                    .size(view_w, view_h)
                    .with_texture(tex, 1.0)
                    .with_texture_scale(transform.scale_x, transform.scale_y)
                    .corner_radius(12.0)
                    .z(1.0),
            );
        }

        // Small logos in a row
        let widths = [100.0, 150.0, 200.0, 300.0];
        let mut x = 60.0;
        for w in widths {
            let h = w * 80.0 / 200.0; // maintain aspect ratio
            quads.push(
                Quad::new()
                    .at(x, 460.0)
                    .size(w, h)
                    .with_texture(tex, 1.0)
                    .corner_radius(8.0),
            );
            x += w + 20.0;
        }

        (Some(tex), quads)
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let (w, h) = match self.renderer {
            Some(ref renderer) => renderer.size(),
            None => return Ok(()),
        };

        let (texture_id, quads) = self.build_mode(w, h);

        let clear = wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.12,
            a: 1.0,
        };

        let renderer = self.renderer.as_mut().unwrap();
        let mut frame = renderer.frame(clear, 0.0)?;
        if let Some(id) = texture_id {
            frame = frame.with_texture_id(id);
        }
        frame.quads(&quads).present()?;
        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attrs = WindowAttributes::default()
            .with_title("Lumina SVG Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(700, 600));

        let window = Arc::new(event_loop.create_window(attrs).unwrap());
        let size = window.inner_size();
        let renderer = pollster::block_on(
            Renderer::from_arc_window(window.clone(), size.width, size.height, event_loop),
        )
        .expect("Failed to create renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.load_svgs();

        println!("Lumina v{} - SVG Demo", lumina::VERSION);
        println!();
        println!("Controls:");
        println!("  1 - Heart SVG (blend levels, sizes, cards)");
        println!("  2 - Star SVG (tiling, clipping, effects)");
        println!("  3 - Gradient Circle (colors, blending)");
        println!("  4 - Logo (ImageFit modes, aspect ratios)");
        println!("  Q/Escape - Quit");
        println!();
        println!("Current mode: {}", self.demo_mode.name());

        self.window.as_ref().unwrap().request_redraw();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::KeyQ | KeyCode::Escape) => {
                        event_loop.exit();
                    }
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.demo_mode = DemoMode::Heart;
                        println!("Mode: {}", self.demo_mode.name());
                        if let Some(ref w) = self.window {
                            w.request_redraw();
                        }
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.demo_mode = DemoMode::Star;
                        println!("Mode: {}", self.demo_mode.name());
                        if let Some(ref w) = self.window {
                            w.request_redraw();
                        }
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.demo_mode = DemoMode::GradientCircle;
                        println!("Mode: {}", self.demo_mode.name());
                        if let Some(ref w) = self.window {
                            w.request_redraw();
                        }
                    }
                    PhysicalKey::Code(KeyCode::Digit4) => {
                        self.demo_mode = DemoMode::Logo;
                        println!("Mode: {}", self.demo_mode.name());
                        if let Some(ref w) = self.window {
                            w.request_redraw();
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(ref mut renderer) = self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.render() {
                    eprintln!("Render error: {e}");
                }
            }
            _ => {}
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
