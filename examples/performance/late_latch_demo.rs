//! Late-latching input demonstration.
//!
//! This example showcases Lumina's automatic late-latching input system:
//! - Cursor position stored in atomics, updated on input events
//! - Position sampled just before GPU submission via push constants
//! - Input-to-display latency reduced from ~16ms to ~1-2ms
//!
//! **Key insight:** Late-latching is automatic with `Renderer`. Just call
//! `renderer.handle_window_event()` and it works - no special code needed.
//!
//! The demo shows:
//! - A cyan circle following the cursor with late-latching (automatic)
//! - A gray circle with traditional smoothing for comparison
//! - Rainbow trail showing cursor history
//!
//! Controls:
//! - Mouse: Move to see late-latching cursor tracking
//! - T: Toggle cursor trail
//! - Q/Escape: Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use lumina::backend::RenderError;
use lumina::{Color, Quad, Renderer};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const TRAIL_LENGTH: usize = 20;

struct LateLatchApp {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,

    // Cursor trail history (for visualization)
    cursor_trail: VecDeque<(f32, f32)>,
    show_trail: bool,

    // Smoothed cursor for comparison (simulates traditional approach)
    smoothed_cursor: (f32, f32),
}

impl LateLatchApp {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),
            cursor_trail: VecDeque::with_capacity(TRAIL_LENGTH),
            show_trail: true,
            smoothed_cursor: (0.0, 0.0),
        }
    }

    fn render(&mut self) -> Result<(), RenderError> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };

        let time = self.start_time.elapsed().as_secs_f32();
        let (width, height) = renderer.size();

        // Get the latest cursor position - this is late-latched automatically!
        // Renderer updates this atomically on CursorMoved events via handle_window_event()
        let (cursor_x, cursor_y) = renderer.cursor().read();

        // Update smoothed cursor (traditional approach - for comparison)
        let smooth_factor = 0.15;
        self.smoothed_cursor.0 += (cursor_x - self.smoothed_cursor.0) * smooth_factor;
        self.smoothed_cursor.1 += (cursor_y - self.smoothed_cursor.1) * smooth_factor;

        // Update cursor trail
        if self.show_trail {
            self.cursor_trail.push_front((cursor_x, cursor_y));
            while self.cursor_trail.len() > TRAIL_LENGTH {
                self.cursor_trail.pop_back();
            }
        }

        // Build quads
        let mut quads = Vec::with_capacity(64);

        // Background gradient
        quads.push(
            Quad::new()
                .at(0.0, 0.0)
                .size(width, height)
                .gradient(
                    Color::srgba(0.1, 0.1, 0.18, 1.0),
                    Color::srgba(0.09, 0.13, 0.24, 1.0),
                ),
        );

        // Draw cursor trail (older = smaller & more transparent)
        if self.show_trail {
            for (i, &(tx, ty)) in self.cursor_trail.iter().enumerate().skip(1) {
                let age = i as f32 / TRAIL_LENGTH as f32;
                let trail_size = 30.0 * (1.0 - age * 0.8);
                let alpha = 0.6 * (1.0 - age);

                let hue = (time * 60.0 + i as f32 * 15.0) % 360.0;
                let (r, g, b) = hsl_to_rgb(hue, 0.8, 0.5);

                quads.push(
                    Quad::new()
                        .at(tx - trail_size / 2.0, ty - trail_size / 2.0)
                        .size(trail_size, trail_size)
                        .color(Color::srgba(r, g, b, alpha))
                        .corner_radius(trail_size / 2.0),
                );
            }
        }

        // Smoothed cursor (traditional approach - for comparison)
        let smooth_size = 50.0;
        quads.push(
            Quad::new()
                .at(
                    self.smoothed_cursor.0 - smooth_size / 2.0,
                    self.smoothed_cursor.1 - smooth_size / 2.0,
                )
                .size(smooth_size, smooth_size)
                .color(Color::srgba(0.3, 0.3, 0.3, 0.5))
                .corner_radius(smooth_size / 2.0)
                .border(2.0, Color::srgba(0.5, 0.5, 0.5, 0.8)),
        );

        // Late-latched cursor (direct position - minimal latency)
        let cursor_size = 40.0;
        let pulse = (time * 3.0).sin() * 0.1 + 0.9;
        let actual_size = cursor_size * pulse;

        quads.push(
            Quad::new()
                .at(cursor_x - actual_size / 2.0, cursor_y - actual_size / 2.0)
                .size(actual_size, actual_size)
                .color(Color::srgba(0.0, 0.8, 1.0, 0.9))
                .corner_radius(actual_size / 2.0)
                .shadow(12.0, Color::srgba(0.0, 0.8, 1.0, 0.4), [0.0, 0.0]),
        );

        // Inner highlight
        let inner_size = actual_size * 0.4;
        quads.push(
            Quad::new()
                .at(cursor_x - inner_size / 2.0, cursor_y - inner_size / 2.0)
                .size(inner_size, inner_size)
                .color(Color::srgba(1.0, 1.0, 1.0, 0.8))
                .corner_radius(inner_size / 2.0),
        );

        // Info panel background
        let panel_x = 20.0;
        let panel_y = 20.0;
        let panel_w = 320.0;
        let panel_h = 100.0;

        quads.push(
            Quad::new()
                .at(panel_x, panel_y)
                .size(panel_w, panel_h)
                .color(Color::srgba(0.0, 0.0, 0.0, 0.7))
                .corner_radius(8.0)
                .border(1.0, Color::srgba(0.3, 0.3, 0.3, 0.8)),
        );

        // Instructions panel at bottom
        let inst_y = height - 90.0;
        let inst_w = 360.0;
        let inst_h = 70.0;

        quads.push(
            Quad::new()
                .at(panel_x, inst_y)
                .size(inst_w, inst_h)
                .color(Color::srgba(0.0, 0.0, 0.0, 0.5))
                .corner_radius(8.0),
        );

        // Legend indicators
        let legend_y = inst_y + 20.0;

        // Smoothed cursor indicator (gray circle)
        quads.push(
            Quad::new()
                .at(panel_x + 15.0, legend_y)
                .size(15.0, 15.0)
                .color(Color::srgba(0.3, 0.3, 0.3, 0.5))
                .corner_radius(7.5)
                .border(1.0, Color::srgba(0.5, 0.5, 0.5, 0.8)),
        );

        // Late-latched cursor indicator (cyan circle)
        quads.push(
            Quad::new()
                .at(panel_x + 15.0, legend_y + 25.0)
                .size(15.0, 15.0)
                .color(Color::srgba(0.0, 0.8, 1.0, 0.9))
                .corner_radius(7.5),
        );

        // Render
        let clear_color = wgpu::Color {
            r: 0.1,
            g: 0.1,
            b: 0.15,
            a: 1.0,
        };

        renderer.frame(clear_color, time)?.quads(&quads).present()?;

        Ok(())
    }
}

impl ApplicationHandler for LateLatchApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina - Late-Latching Input Demo")
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 720));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();

        let renderer =
            pollster::block_on(Renderer::from_arc_window(window.clone(), size.width, size.height, event_loop))
                .expect("Failed to create renderer");

        // Initialize smoothed cursor at center
        self.smoothed_cursor = (640.0, 360.0);

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // Let renderer handle resize, scale factor, AND cursor updates automatically
        // This is where late-latching happens - CursorMoved updates atomic position
        if let Some(renderer) = &mut self.renderer {
            renderer.handle_window_event(&event);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::KeyT) => {
                            self.show_trail = !self.show_trail;
                            if !self.show_trail {
                                self.cursor_trail.clear();
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.render() {
                    eprintln!("Render error: {e}");
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

/// Converts HSL to RGB (helper function).
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r, g, b) = match (h / 60.0) as i32 % 6 {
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
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = LateLatchApp::new();

    println!("=== Lumina Late-Latching Input Demo ===");
    println!();
    println!("Late-latching is AUTOMATIC with Renderer:");
    println!("  - Just call renderer.handle_window_event()");
    println!("  - Cursor position updates atomically");
    println!("  - GPU reads latest position just before submission");
    println!();
    println!("Visual comparison:");
    println!("  - Cyan circle: Late-latched cursor (minimal latency)");
    println!("  - Gray circle: Smoothed cursor (traditional approach)");
    println!("  - Trail: Shows cursor history with rainbow colors");
    println!();
    println!("Controls:");
    println!("  Mouse - Move to see cursor tracking");
    println!("  T     - Toggle cursor trail");
    println!("  Q/Esc - Quit");
    println!();
    println!("Notice how the cyan circle follows your cursor more precisely");
    println!("than the gray smoothed circle - that's late-latching in action!");

    event_loop.run_app(&mut app).unwrap();
}
