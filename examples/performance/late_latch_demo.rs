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

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{Color, Quad};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const TRAIL_LENGTH: usize = 20;

struct LateLatchApp {
    // Cursor trail history (for visualization)
    cursor_trail: VecDeque<(f32, f32)>,
    show_trail: bool,

    // Smoothed cursor for comparison (simulates traditional approach)
    smoothed_cursor: (f32, f32),
}

impl LateLatchApp {
    fn new() -> Self {
        Self {
            cursor_trail: VecDeque::with_capacity(TRAIL_LENGTH),
            show_trail: true,
            smoothed_cursor: (0.0, 0.0),
        }
    }
}

impl App for LateLatchApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        // Initialize smoothed cursor at the window center.
        let (width, height) = renderer.size();
        self.smoothed_cursor = (width / 2.0, height / 2.0);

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
        Ok(())
    }

    // Pulsing cursor and rainbow trail animate continuously.
    fn is_animating(&self) -> bool {
        true
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state.is_pressed()
        {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                    cx.exit();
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

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let time = frame.time;
        let (width, height) = (frame.width, frame.height);

        // Get the latest cursor position - this is late-latched automatically!
        // Renderer updates this atomically on CursorMoved events via handle_window_event()
        let (cursor_x, cursor_y) = frame.renderer.cursor().read();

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
        quads.push(Quad::new().at(0.0, 0.0).size(width, height).gradient(
            Color::srgba(0.1, 0.1, 0.18, 1.0),
            Color::srgba(0.09, 0.13, 0.24, 1.0),
        ));

        // Draw cursor trail (older = smaller & more transparent)
        if self.show_trail {
            for (i, &(tx, ty)) in self.cursor_trail.iter().enumerate().skip(1) {
                let age = i as f32 / TRAIL_LENGTH as f32;
                let trail_size = 30.0 * (1.0 - age * 0.8);
                let alpha = 0.6 * (1.0 - age);

                let hue = ((time * 60.0 + i as f64 * 15.0) % 360.0) as f32;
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
        let pulse = (time * 3.0).sin() as f32 * 0.1 + 0.9;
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
        let panel_w = 360.0;
        let panel_h = 104.0;

        quads.push(
            Quad::new()
                .at(panel_x, panel_y)
                .size(panel_w, panel_h)
                .color(Color::srgba(0.0, 0.0, 0.0, 0.72))
                .corner_radius(8.0)
                .border(1.0, Color::srgba(0.3, 0.35, 0.45, 0.8)),
        );

        // Instructions & legend panel at bottom
        let inst_y = height - 96.0;
        let inst_w = 400.0;
        let inst_h = 76.0;

        quads.push(
            Quad::new()
                .at(panel_x, inst_y)
                .size(inst_w, inst_h)
                .color(Color::srgba(0.0, 0.0, 0.0, 0.6))
                .corner_radius(8.0)
                .border(1.0, Color::srgba(0.3, 0.35, 0.45, 0.5)),
        );

        // Legend indicators
        let legend_y = inst_y + 18.0;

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
                .at(panel_x + 15.0, legend_y + 26.0)
                .size(15.0, 15.0)
                .color(Color::srgba(0.0, 0.8, 1.0, 0.9))
                .corner_radius(7.5),
        );

        #[cfg(feature = "text")]
        {
            // Top-left info panel labels
            frame
                .renderer
                .text("Late-Latching Input Demo")
                .at(panel_x + 14.0, panel_y + 12.0)
                .size(15.0)
                .color(Color::WHITE)
                .queue();
            frame
                .renderer
                .text("Mode: Late-Latched (atomic cursor read)")
                .at(panel_x + 14.0, panel_y + 36.0)
                .size(13.0)
                .color(Color::srgba(0.4, 0.9, 1.0, 0.95))
                .queue();
            let cursor_info = format!(
                "Cursor: ({cursor_x:.0}, {cursor_y:.0})  |  Trail: {}",
                if self.show_trail { "ON" } else { "OFF" }
            );
            frame
                .renderer
                .text(&cursor_info)
                .at(panel_x + 14.0, panel_y + 58.0)
                .size(12.5)
                .color(Color::srgba(0.84, 0.88, 0.96, 0.9))
                .queue();
            frame
                .renderer
                .text("Move mouse | T: Toggle trail | Q/Esc: Quit")
                .at(panel_x + 14.0, panel_y + 80.0)
                .size(12.0)
                .color(Color::srgba(0.68, 0.74, 0.86, 0.9))
                .queue();

            // Bottom legend labels aligned with the gray & cyan indicator circles
            frame
                .renderer
                .text("Gray: Smoothed cursor (lagged comparison)")
                .at(panel_x + 38.0, legend_y)
                .size(13.0)
                .color(Color::srgba(0.82, 0.84, 0.88, 0.92))
                .queue();
            frame
                .renderer
                .text("Cyan: Late-latched cursor (minimal latency)")
                .at(panel_x + 38.0, legend_y + 26.0)
                .size(13.0)
                .color(Color::srgba(0.45, 0.92, 1.0, 0.95))
                .queue();
        }

        // Render
        let clear_color = wgpu::Color {
            r: 0.1,
            g: 0.1,
            b: 0.15,
            a: 1.0,
        };

        frame
            .renderer
            .frame(clear_color, time)?
            .quads(&quads)
            .present()?;

        Ok(())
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
    AppLoop::new("Lumina - Late-Latching Input Demo")
        .size(1280, 720)
        .run(LateLatchApp::new())
        .expect("event loop failed");
}
