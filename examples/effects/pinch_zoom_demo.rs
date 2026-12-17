//! Pinch-to-Zoom Demo
//!
//! Demonstrates trackpad pinch-to-zoom via `WindowEvent::PinchGesture`. A colorful
//! grid of nested squares responds to two-finger pinch with smooth scaling around
//! the cursor position. The pattern makes zoom level immediately obvious.
//!
//! Controls:
//! - **Trackpad pinch**: Zoom in/out
//! - **Scroll**: Pan the view
//! - **R**: Reset zoom and position
//! - **Q/Escape**: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Instant;

use lumina::Quad;
use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const WINDOW_WIDTH: u32 = 900;
const WINDOW_HEIGHT: u32 = 700;
const MIN_ZOOM: f32 = 0.05;
const MAX_ZOOM: f32 = 30.0;

// ============================================================================
// Zoom State
// ============================================================================

struct ZoomState {
    /// Current zoom level (1.0 = 100%).
    scale: f32,
    /// Pan offset in logical pixels (before zoom).
    offset_x: f32,
    offset_y: f32,
    /// Cursor position for zoom-toward-cursor.
    cursor_x: f32,
    cursor_y: f32,
}

impl ZoomState {
    fn new() -> Self {
        Self {
            scale: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
            cursor_x: WINDOW_WIDTH as f32 / 2.0,
            cursor_y: WINDOW_HEIGHT as f32 / 2.0,
        }
    }

    fn reset(&mut self) {
        self.scale = 1.0;
        self.offset_x = 0.0;
        self.offset_y = 0.0;
    }

    /// Apply a magnification delta, zooming toward the cursor position.
    fn magnify(&mut self, delta: f32) {
        let old_scale = self.scale;
        self.scale = (self.scale * (1.0 + delta)).clamp(MIN_ZOOM, MAX_ZOOM);
        let ratio = self.scale / old_scale;

        // Adjust offset so the point under the cursor stays fixed.
        self.offset_x = self.cursor_x - ratio * (self.cursor_x - self.offset_x);
        self.offset_y = self.cursor_y - ratio * (self.cursor_y - self.offset_y);
    }

    /// Pan by pixel delta.
    fn pan(&mut self, dx: f32, dy: f32) {
        self.offset_x += dx;
        self.offset_y += dy;
    }

    /// Transform a world-space point to screen space.
    fn world_to_screen(&self, wx: f32, wy: f32) -> (f32, f32) {
        (
            wx * self.scale + self.offset_x,
            wy * self.scale + self.offset_y,
        )
    }
}

// ============================================================================
// Color Palette
// ============================================================================

fn palette(index: usize) -> Color {
    const COLORS: &[(f32, f32, f32)] = &[
        (0.95, 0.26, 0.21), // Red
        (0.91, 0.12, 0.39), // Pink
        (0.61, 0.15, 0.69), // Purple
        (0.40, 0.23, 0.72), // Deep Purple
        (0.25, 0.32, 0.71), // Indigo
        (0.13, 0.59, 0.95), // Blue
        (0.01, 0.66, 0.96), // Light Blue
        (0.00, 0.74, 0.83), // Cyan
        (0.00, 0.59, 0.53), // Teal
        (0.30, 0.69, 0.31), // Green
        (0.55, 0.76, 0.29), // Light Green
        (0.80, 0.86, 0.22), // Lime
        (1.00, 0.92, 0.23), // Yellow
        (1.00, 0.76, 0.03), // Amber
        (1.00, 0.60, 0.00), // Orange
        (1.00, 0.34, 0.13), // Deep Orange
    ];
    let (r, g, b) = COLORS[index % COLORS.len()];
    Color::srgba(r, g, b, 1.0)
}

// ============================================================================
// Pattern Generation
// ============================================================================

fn generate_quads(
    zoom: &ZoomState,
    viewport_w: f32,
    viewport_h: f32,
    time: f64,
    fps: f32,
) -> Vec<Quad> {
    let mut quads = Vec::new();

    // Background
    quads.push(
        Quad::new()
            .size(viewport_w, viewport_h)
            .color(Color::srgba(0.04, 0.04, 0.06, 1.0)),
    );

    let cell_size = 80.0;
    let cols = 14;
    let rows = 10;
    let grid_w = cols as f32 * cell_size;
    let grid_h = rows as f32 * cell_size;

    // Center the grid in the world
    let base_x = (viewport_w - grid_w) / 2.0;
    let base_y = (viewport_h - grid_h) / 2.0;

    for row in 0..rows {
        for col in 0..cols {
            let wx = base_x + col as f32 * cell_size;
            let wy = base_y + row as f32 * cell_size;

            let (sx, sy) = zoom.world_to_screen(wx, wy);
            let sz = cell_size * zoom.scale;

            // Frustum cull: skip tiles entirely off-screen
            if sx + sz < -50.0
                || sy + sz < -50.0
                || sx > viewport_w + 50.0
                || sy > viewport_h + 50.0
            {
                continue;
            }

            let idx = (row * cols + col) as usize;
            let color_idx = (row + col) as usize;
            let base_color = palette(color_idx);

            // Outer cell
            let corner = (4.0 * zoom.scale).min(sz * 0.15);
            quads.push(
                Quad::new()
                    .at(sx, sy)
                    .size(sz, sz)
                    .color(base_color.with_alpha(0.85))
                    .corner_radii([corner, corner, corner, corner])
                    .border(
                        (1.0 * zoom.scale).clamp(0.5, 3.0),
                        Color::WHITE.with_alpha(0.15),
                    ),
            );

            // Inner diamond / nested square — rotates gently
            let inner_sz = sz * 0.45;
            let inner_x = sx + (sz - inner_sz) / 2.0;
            let inner_y = sy + (sz - inner_sz) / 2.0;
            let phase = time * 0.3 + idx as f64 * 0.2;
            let rotation = phase.sin() as f32 * 15.0;
            let inner_corner = (2.0 * zoom.scale).min(inner_sz * 0.15);

            let inner_color = palette(color_idx + 5);
            quads.push(
                Quad::new()
                    .at(inner_x, inner_y)
                    .size(inner_sz, inner_sz)
                    .color(inner_color.with_alpha(0.9))
                    .corner_radii([inner_corner, inner_corner, inner_corner, inner_corner])
                    .rotate_degrees(rotation)
                    .transform_origin(0.5, 0.5),
            );

            // Tiny center dot
            let dot_sz = sz * 0.1;
            let dot_x = sx + (sz - dot_sz) / 2.0;
            let dot_y = sy + (sz - dot_sz) / 2.0;
            quads.push(
                Quad::new()
                    .at(dot_x, dot_y)
                    .size(dot_sz, dot_sz)
                    .color(Color::WHITE.with_alpha(0.7))
                    .corner_radii([dot_sz / 2.0; 4]),
            );
        }
    }

    // HUD overlay: zoom percentage
    let zoom_pct = zoom.scale * 100.0;
    let hud_w = 120.0;
    let hud_h = 36.0;
    let hud_x = viewport_w - hud_w - 16.0;
    let hud_y = 16.0;
    quads.push(
        Quad::new()
            .at(hud_x, hud_y)
            .size(hud_w, hud_h)
            .color(Color::srgba(0.0, 0.0, 0.0, 0.6))
            .corner_radii([8.0; 4]),
    );

    // Zoom bar normalized in log space across MIN_ZOOM..=MAX_ZOOM (5%..=3000%).
    let zoom_t =
        ((zoom.scale.ln() - MIN_ZOOM.ln()) / (MAX_ZOOM.ln() - MIN_ZOOM.ln())).clamp(0.0, 1.0);
    let bar_w = (hud_w - 16.0) * zoom_t;
    let bar_color = if zoom_pct > 100.0 {
        Color::srgba(0.3, 0.85, 0.4, 0.8)
    } else {
        Color::srgba(0.3, 0.6, 1.0, 0.8)
    };
    quads.push(
        Quad::new()
            .at(hud_x + 8.0, hud_y + 12.0)
            .size(bar_w, 12.0)
            .color(bar_color)
            .corner_radii([6.0; 4]),
    );

    // FPS pill — below zoom bar
    let fps_y = hud_y + hud_h + 8.0;
    let fps_w = 60.0;
    let fps_h = 24.0;
    let fps_x = viewport_w - fps_w - 16.0;
    quads.push(
        Quad::new()
            .at(fps_x, fps_y)
            .size(fps_w, fps_h)
            .color(Color::srgba(0.0, 0.0, 0.0, 0.6))
            .corner_radii([6.0; 4]),
    );

    // FPS bar fill — maps 0..144 fps to full width
    let fps_fill = (fps / 144.0).clamp(0.0, 1.0);
    let fps_bar_color = if fps > 55.0 {
        Color::srgba(0.3, 0.85, 0.4, 0.7) // green = good
    } else if fps > 30.0 {
        Color::srgba(1.0, 0.76, 0.03, 0.7) // amber = ok
    } else {
        Color::srgba(0.95, 0.26, 0.21, 0.7) // red = bad
    };
    quads.push(
        Quad::new()
            .at(fps_x + 4.0, fps_y + 7.0)
            .size((fps_w - 8.0) * fps_fill, 10.0)
            .color(fps_bar_color)
            .corner_radii([5.0; 4]),
    );

    // Crosshair at cursor position to show zoom center
    let ch_size = 20.0;
    let ch_thick = 2.0;
    let ch_color = Color::WHITE.with_alpha(0.25);
    quads.push(
        Quad::new()
            .at(
                zoom.cursor_x - ch_thick / 2.0,
                zoom.cursor_y - ch_size / 2.0,
            )
            .size(ch_thick, ch_size)
            .color(ch_color)
            .corner_radii([1.0; 4]),
    );
    quads.push(
        Quad::new()
            .at(
                zoom.cursor_x - ch_size / 2.0,
                zoom.cursor_y - ch_thick / 2.0,
            )
            .size(ch_size, ch_thick)
            .color(ch_color)
            .corner_radii([1.0; 4]),
    );

    #[cfg(feature = "text")]
    quads.push(
        Quad::new()
            .at(16.0, viewport_h - 44.0)
            .size(340.0, 28.0)
            .color(Color::srgba(0.0, 0.0, 0.0, 0.65))
            .corner_radii([6.0; 4]),
    );

    quads
}

// ============================================================================
// FPS Counter
// ============================================================================

struct FpsCounter {
    frame_count: u32,
    last_update: Instant,
    fps: f32,
}

impl FpsCounter {
    fn new() -> Self {
        Self {
            frame_count: 0,
            last_update: Instant::now(),
            fps: 0.0,
        }
    }

    fn tick(&mut self) {
        self.frame_count += 1;
        let elapsed = self.last_update.elapsed().as_secs_f32();
        if elapsed >= 0.5 {
            self.fps = self.frame_count as f32 / elapsed;
            self.frame_count = 0;
            self.last_update = Instant::now();
        }
    }
}

// ============================================================================
// Application
// ============================================================================

struct PinchZoomApp {
    zoom: ZoomState,
    fps: FpsCounter,
}

impl PinchZoomApp {
    fn new() -> Self {
        Self {
            zoom: ZoomState::new(),
            fps: FpsCounter::new(),
        }
    }
}

impl App for PinchZoomApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina Pinch-to-Zoom Demo");
        println!("  Pinch trackpad to zoom in/out");
        println!("  Scroll to pan");
        println!("  R to reset  |  Q/Escape to quit");
        Ok(())
    }

    // The nested squares rotate continuously, so redraw every visible frame.
    fn is_animating(&self) -> bool {
        true
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => cx.exit(),
                    PhysicalKey::Code(KeyCode::KeyR) => self.zoom.reset(),
                    _ => {}
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                let scale_factor = cx.renderer.scale_factor();
                self.zoom.cursor_x = position.x as f32 / scale_factor;
                self.zoom.cursor_y = position.y as f32 / scale_factor;
            }

            WindowEvent::PinchGesture { delta, .. } => {
                self.zoom.magnify(*delta as f32);
            }

            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    winit::event::MouseScrollDelta::LineDelta(x, y) => (x * 40.0, y * 40.0),
                    winit::event::MouseScrollDelta::PixelDelta(pos) => (pos.x as f32, pos.y as f32),
                };
                self.zoom.pan(dx, dy);
            }

            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        self.fps.tick();
        let (w, h) = (frame.width, frame.height);
        let time = frame.time;
        let quads = generate_quads(&self.zoom, w, h, time, self.fps.fps);

        // HUD text: zoom % and FPS
        #[cfg(feature = "text")]
        {
            let zoom_pct = self.zoom.scale * 100.0;
            let zoom_label = format!("{:.0}%", zoom_pct);
            let fps_label = format!("{:.0} fps", self.fps.fps);

            let hud_x = w - 120.0 - 16.0;
            frame
                .renderer
                .text(&zoom_label)
                .at(hud_x + 8.0, 20.0)
                .size(13.0)
                .color(Color::WHITE)
                .font_weight(700)
                .queue();
            frame
                .renderer
                .text(&fps_label)
                .at(w - 60.0 - 16.0 + 4.0, 58.0)
                .size(11.0)
                .color(Color::WHITE.with_alpha(0.85))
                .queue();
            frame
                .renderer
                .text("Pinch: Zoom | Scroll: Pan | R: Reset | Q/Esc: Quit")
                .at(26.0, h - 37.0)
                .size(12.0)
                .color(Color::WHITE.with_alpha(0.85))
                .queue();
        }

        frame
            .renderer
            .frame(
                wgpu::Color {
                    r: 0.04,
                    g: 0.04,
                    b: 0.06,
                    a: 1.0,
                },
                time,
            )?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina — Pinch-to-Zoom")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .run(PinchZoomApp::new())
        .expect("event loop failed");
}
