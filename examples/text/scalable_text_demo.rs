//! Scalable (SDF) view text demo — raster vs MTSDF under size animation.
//!
//! Two identical labels pulse their font size continuously. The top one is
//! plain raster text: every unique size rasterizes a fresh set of glyph
//! bitmaps, churning the raster atlas and going soft between cached sizes.
//! The bottom one opts into resolution-independent rendering with
//! [`View::text_scalable`]: one MTSDF glyph per character serves every size,
//! staying sharp through the whole pulse.
//!
//! Run with the SDF pipeline:
//!
//! ```bash
//! cargo run --example scalable_text_demo --features text-sdf
//! ```
//!
//! Run *without* `--features text-sdf` to see the graceful fallback: the
//! scalable label compiles and renders identically to the raster one.
//!
//! Controls:
//! - Space: pause/resume the pulse
//! - Q/Escape: quit

use std::sync::Arc;
use std::time::Instant;

use lumina::{Color, Renderer, View, ViewTree};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const BG: Color = Color::rgb(18, 18, 26);
const CARD: Color = Color::rgb(28, 28, 40);

/// One labeled comparison row: a caption plus the pulsing sample text.
fn row(caption: &str, sample: View) -> View {
    let caption = View::new()
        .text(caption)
        .font_size(13.0)
        .with_style(|s| s.height(20.0).text_color(Color::srgb(0.55, 0.57, 0.66)));

    View::new()
        .with_style(|s| {
            s.column()
                .flex_basis(0.0)
                .flex_grow(1.0)
                .padding(20.0)
                .gap(8.0)
                .background(CARD)
                .corner_radius(16.0)
        })
        .child(caption)
        .child(sample)
}

fn build_ui(width: f32, height: f32, font_size: f32) -> View {
    // The sample views are identical except for the one flag under test.
    let raster = View::new()
        .text("Grow 123")
        .font_size(font_size)
        .text_color(Color::WHITE)
        .with_style(|s| s.flex_grow(1.0));
    let scalable = View::new()
        .text("Grow 123")
        .font_size(font_size)
        .text_scalable()
        .text_color(Color::WHITE)
        .with_style(|s| s.flex_grow(1.0));

    View::new()
        .with_style(move |s| {
            s.width(width)
                .height(height)
                .column()
                .padding(24.0)
                .gap(16.0)
                .background(BG)
        })
        .child(row("RASTER — re-rasterized per size", raster))
        .child(row("SCALABLE — one MTSDF glyph, any size", scalable))
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,
    paused_at: Option<f32>,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),
            paused_at: None,
        }
    }

    fn render(&mut self) {
        let Some(ref mut renderer) = self.renderer else {
            return;
        };

        let (w, h) = renderer.size();
        let time = self
            .paused_at
            .unwrap_or_else(|| self.start_time.elapsed().as_secs_f32());

        // Pulse between 14px and 58px. Raster text rasterizes a fresh bitmap
        // set at nearly every frame of this sweep; SDF text never does.
        let font_size = 36.0 + 22.0 * (time * 1.2).sin();

        let ui = build_ui(w, h, font_size);
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");

        let clear_color = wgpu::Color {
            r: 0.018,
            g: 0.018,
            b: 0.035,
            a: 1.0,
        };
        // frame().view_tree() renders through the clipped path — the same
        // route widget toolkits take, which is where the scalable lane lives.
        let result = renderer
            .frame(clear_color, time)
            .map(|frame| frame.view_tree(&mut tree).present());
        match result {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => eprintln!("Render error: {e}"),
            Err(e) => eprintln!("Frame error: {e}"),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Scalable Text Demo — raster vs MTSDF")
            .with_inner_size(winit::dpi::LogicalSize::new(720, 480));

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

        println!("Lumina Scalable Text Demo");
        println!("=========================");
        println!();
        if cfg!(feature = "text-sdf") {
            println!("text-sdf ENABLED — the bottom label renders via MTSDF.");
        } else {
            println!("text-sdf DISABLED — both labels raster (graceful fallback).");
            println!("Re-run with: cargo run --example scalable_text_demo --features text-sdf");
        }
        println!();
        println!("Space: pause/resume    Q/Escape: quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => event_loop.exit(),
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.paused_at = match self.paused_at {
                            // Resume where the pulse left off.
                            Some(at) => {
                                self.start_time = Instant::now()
                                    - std::time::Duration::from_secs_f32(at.max(0.0));
                                None
                            }
                            None => Some(self.start_time.elapsed().as_secs_f32()),
                        };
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
                self.render();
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
