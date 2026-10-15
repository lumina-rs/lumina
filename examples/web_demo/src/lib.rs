//! Lumina Dashboard Demo
//!
//! Demonstrates the hybrid HTML+Canvas architecture for web applications:
//! - HTML handles text, accessibility, and interactive elements
//! - Lumina (Canvas) renders GPU-accelerated visuals: backgrounds, charts, effects
//!
//! This pattern gives you the best of both worlds:
//! - Native text rendering and a11y from the browser
//! - 60fps GPU-accelerated data visualization
//!
//! # Building
//!
//! ```bash
//! cd examples/web_demo
//! trunk serve
//! ```

#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use lumina::{request_animation_frame, LuminaApp};

/// Color constants matching the CSS theme
mod colors {
    pub const BG: (f64, f64, f64) = (0.078, 0.078, 0.11); // #14141c
    pub const ACCENT_GREEN: (f32, f32, f32) = (0.302, 0.741, 0.455);
}

/// Get sidebar width from DOM (returns 0 if hidden)
fn get_sidebar_width() -> f32 {
    let window = match web_sys::window() {
        Some(w) => w,
        None => return 0.0,
    };
    let document = match window.document() {
        Some(d) => d,
        None => return 0.0,
    };

    // Check if sidebar exists and is visible
    if let Some(sidebar) = document.query_selector(".sidebar").ok().flatten() {
        let rect = sidebar.get_bounding_client_rect();
        let width = rect.width() as f32;
        // If width is very small, sidebar is hidden
        if width > 10.0 {
            return width;
        }
    }
    0.0
}

/// Simulated chart data points
const CHART_POINTS: usize = 60;

/// Application state
struct AppState {
    app: LuminaApp,
    time: f64,
    chart_data: Vec<f32>,
    frame_count: u32,
    last_fps_update: f64,
}

impl AppState {
    fn new(app: LuminaApp) -> Self {
        // Initialize chart with some sample data
        let chart_data: Vec<f32> = (0..CHART_POINTS)
            .map(|i| {
                let t = i as f32 / CHART_POINTS as f32;
                0.5 + 0.3 * (t * 8.0).sin() + 0.1 * (t * 20.0).cos()
            })
            .collect();

        Self {
            app,
            time: 0.0,
            chart_data,
            frame_count: 0,
            last_fps_update: 0.0,
        }
    }

    fn update(&mut self, dt: f32) {
        self.time += f64::from(dt);
        self.frame_count += 1;

        // Update FPS display every 500ms
        if self.time - self.last_fps_update > 0.5 {
            let fps = (self.frame_count as f64 / (self.time - self.last_fps_update)).round() as u32;
            self.last_fps_update = self.time;
            self.frame_count = 0;

            // Update HTML FPS counter
            if let Some(window) = web_sys::window() {
                if let Some(document) = window.document() {
                    if let Some(el) = document.get_element_by_id("fps-value") {
                        el.set_text_content(Some(&fps.to_string()));
                    }
                }
            }
        }

        // Animate chart data (simulate live data)
        self.update_chart_data();
    }

    fn update_chart_data(&mut self) {
        // Shift data left and add new point
        for i in 0..CHART_POINTS - 1 {
            self.chart_data[i] = self.chart_data[i + 1];
        }

        // Generate new data point with some randomness
        let base = 0.5 + 0.2 * (self.time * 0.5).sin() as f32;
        let noise = ((self.time * 13.7).sin() * 0.1 + (self.time * 7.3).cos() * 0.05) as f32;
        self.chart_data[CHART_POINTS - 1] = (base + noise).clamp(0.1, 0.9);
    }

    fn render(&mut self) {
        let w = self.app.logical_width();
        let h = self.app.logical_height();

        self.app.begin_frame();

        // Render subtle background gradient
        self.render_background(w, h);

        // Render the chart visualization
        self.render_chart(w, h);

        // Present the frame
        let (bg_r, bg_g, bg_b) = colors::BG;
        let _ = self.app.end_frame(bg_r, bg_g, bg_b);
    }

    /// Query the DOM for the actual chart-area element bounds, clipped to panel and viewport
    fn get_chart_area_bounds(&self) -> (f32, f32, f32, f32) {
        let window = match web_sys::window() {
            Some(w) => w,
            None => return (0.0, 0.0, 0.0, 0.0),
        };
        let document = match window.document() {
            Some(d) => d,
            None => return (0.0, 0.0, 0.0, 0.0),
        };
        let element = match document.get_element_by_id("chart-area") {
            Some(e) => e,
            None => return (0.0, 0.0, 0.0, 0.0),
        };

        let rect = element.get_bounding_client_rect();

        // Get viewport dimensions
        let viewport_w = window
            .inner_width()
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(800.0) as f32;
        let viewport_h = window
            .inner_height()
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(600.0) as f32;

        let x = rect.x() as f32;
        let y = rect.y() as f32;
        let mut w = rect.width() as f32;
        let mut h = rect.height() as f32;

        // Clip to parent panel bounds if available
        if let Some(panel) = document.query_selector(".chart-panel").ok().flatten() {
            let panel_rect = panel.get_bounding_client_rect();
            let panel_bottom = panel_rect.bottom() as f32 - 16.0; // margin for border/padding
            let panel_right = panel_rect.right() as f32 - 8.0;

            // Only clip if the panel bounds are valid (panel is visible)
            if panel_rect.width() > 50.0 && panel_rect.height() > 50.0 {
                // Clip width
                if x + w > panel_right {
                    w = (panel_right - x).max(0.0);
                }
                // Clip height
                if y + h > panel_bottom {
                    h = (panel_bottom - y).max(0.0);
                }
            }
        }

        // Also clip to viewport (with margin for footer)
        let max_w = (viewport_w - x - 16.0).max(0.0);
        let max_h = (viewport_h - y - 60.0).max(0.0);

        (x, y, w.min(max_w), h.min(max_h))
    }

    fn render_background(&mut self, w: f32, h: f32) {
        // Subtle gradient overlay at the top
        self.app
            .draw_rect(0.0, 0.0, w, 150.0, 0.10, 0.10, 0.14, 0.3);

        // Sidebar background tint (only if sidebar is visible)
        let sidebar_width = get_sidebar_width();
        if sidebar_width > 0.0 {
            self.app
                .draw_rect(0.0, 0.0, sidebar_width, h, 0.06, 0.06, 0.08, 0.5);
        }
    }

    fn render_chart(&mut self, _w: f32, _h: f32) {
        // Get actual chart area position from DOM
        let (chart_x, chart_y, chart_w, chart_h) = self.get_chart_area_bounds();

        // Skip rendering if we couldn't find the element or it's too small
        if chart_w < 100.0 || chart_h < 50.0 {
            return;
        }

        // Add padding inside the chart area to ensure nothing renders outside bounds
        let padding_x = 24.0;
        let padding_y = 20.0;
        let chart_x = chart_x + padding_x;
        let chart_y = chart_y + padding_y;
        let chart_w = chart_w - padding_x * 2.0;
        let chart_h = chart_h - padding_y * 2.0;

        // Extra safety check after padding
        if chart_w < 50.0 || chart_h < 30.0 {
            return;
        }

        // Render grid lines
        self.render_chart_grid(chart_x, chart_y, chart_w, chart_h);

        // Render area fill under the line
        self.render_chart_area(chart_x, chart_y, chart_w, chart_h);

        // Render the line chart
        self.render_chart_line(chart_x, chart_y, chart_w, chart_h);

        // Render current value indicator
        self.render_chart_indicator(chart_x, chart_y, chart_w, chart_h);
    }

    fn render_chart_grid(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let grid_color = (0.3, 0.3, 0.35, 0.15);

        // Horizontal grid lines
        for i in 0..=4 {
            let line_y = y + (i as f32 / 4.0) * h;
            self.app.draw_rect(
                x,
                line_y,
                w,
                1.0,
                grid_color.0,
                grid_color.1,
                grid_color.2,
                grid_color.3,
            );
        }

        // Vertical grid lines
        for i in 0..=6 {
            let line_x = x + (i as f32 / 6.0) * w;
            self.app.draw_rect(
                line_x,
                y,
                1.0,
                h,
                grid_color.0,
                grid_color.1,
                grid_color.2,
                grid_color.3,
            );
        }
    }

    fn render_chart_area(&mut self, x: f32, y: f32, w: f32, h: f32) {
        // Render filled area under the chart line using vertical bars
        // Match the inset from render_chart_line
        let inset = 4.0;
        let area_w = w - inset * 2.0;
        let area_x = x + inset;
        let bar_width = area_w / (CHART_POINTS as f32);

        for (i, &value) in self.chart_data.iter().enumerate() {
            let bar_x = area_x + (i as f32) * bar_width;
            let bar_h = value * h;
            let bar_y = y + h - bar_h;

            // Gradient effect: more opaque at top, fading to bottom
            let alpha = 0.15 * value;
            self.app.draw_rect(
                bar_x,
                bar_y,
                bar_width + 1.0, // Slight overlap to avoid gaps
                bar_h,
                colors::ACCENT_GREEN.0,
                colors::ACCENT_GREEN.1,
                colors::ACCENT_GREEN.2,
                alpha,
            );
        }
    }

    fn render_chart_line(&mut self, x: f32, y: f32, w: f32, h: f32) {
        // Inset the line slightly from edges to keep everything within bounds
        let inset = 4.0;
        let line_w = w - inset * 2.0;
        let line_x = x + inset;
        let point_spacing = line_w / (CHART_POINTS as f32 - 1.0);

        // Render line segments as thin rectangles
        for i in 0..CHART_POINTS - 1 {
            let x1 = line_x + (i as f32) * point_spacing;
            let y1 = y + h - self.chart_data[i] * h;
            let x2 = line_x + ((i + 1) as f32) * point_spacing;
            let y2 = y + h - self.chart_data[i + 1] * h;

            // Calculate line segment properties
            let dx = x2 - x1;
            let dy = y2 - y1;
            let length = (dx * dx + dy * dy).sqrt();
            let angle = dy.atan2(dx);

            // Draw rotated rectangle for the line segment
            let line_width = 2.5;
            let mid_x = (x1 + x2) / 2.0;
            let mid_y = (y1 + y2) / 2.0;

            // Use styled rect with rotation for proper line rendering
            self.app.draw_styled_rect(
                mid_x - length / 2.0,
                mid_y - line_width / 2.0,
                length,
                line_width,
                colors::ACCENT_GREEN.0,
                colors::ACCENT_GREEN.1,
                colors::ACCENT_GREEN.2,
                1.0,
                1.0, // small corner radius
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,   // no border
                0.0,   // no shadow
                angle, // rotation
                0.0,   // no distortion
            );
        }

        // Render small dots at each data point
        for (i, &value) in self.chart_data.iter().enumerate() {
            let px = line_x + (i as f32) * point_spacing;
            let py = y + h - value * h;

            // Only render every 5th point to avoid clutter (skip last point - indicator handles it)
            if i % 5 == 0 && i != CHART_POINTS - 1 {
                let dot_size = 4.0;
                self.app.draw_styled_rect(
                    px - dot_size / 2.0,
                    py - dot_size / 2.0,
                    dot_size,
                    dot_size,
                    colors::ACCENT_GREEN.0,
                    colors::ACCENT_GREEN.1,
                    colors::ACCENT_GREEN.2,
                    1.0,
                    dot_size / 2.0, // circle
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                );
            }
        }
    }

    fn render_chart_indicator(&mut self, x: f32, y: f32, w: f32, h: f32) {
        // Render a pulsing indicator at the current (last) data point
        // Position slightly inset from the right edge to stay within bounds
        let current_value = self.chart_data[CHART_POINTS - 1];
        let px = x + w - 8.0; // Inset from right edge
        let py = y + h - current_value * h;

        // Outer glow ring (pulsing)
        let pulse = (self.time * 3.0).sin() as f32 * 0.3 + 0.7;
        let ring_size = 14.0 * pulse;
        self.app.draw_styled_rect(
            px - ring_size / 2.0,
            py - ring_size / 2.0,
            ring_size,
            ring_size,
            colors::ACCENT_GREEN.0,
            colors::ACCENT_GREEN.1,
            colors::ACCENT_GREEN.2,
            0.3 * pulse,
            ring_size / 2.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            10.0,
            0.0,
            0.0,
        );
    }
}

/// Resize the canvas to match window size
fn resize_canvas(canvas: &web_sys::HtmlCanvasElement) {
    let window = match web_sys::window() {
        Some(w) => w,
        None => return,
    };

    let width = window
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(800.0) as u32;
    let height = window
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(600.0) as u32;
    let dpr = window.device_pixel_ratio();

    canvas.set_width((width as f64 * dpr) as u32);
    canvas.set_height((height as f64 * dpr) as u32);
}

/// Entry point for the WASM module
#[wasm_bindgen(start)]
pub async fn main() -> Result<(), JsValue> {
    // Better panic messages in browser console
    console_error_panic_hook::set_once();

    web_sys::console::log_1(&"Lumina Dashboard Demo starting...".into());

    // Initialize canvas size
    let window = web_sys::window().ok_or("No window")?;
    let document = window.document().ok_or("No document")?;

    let canvas = document
        .get_element_by_id("lumina-canvas")
        .ok_or("Canvas not found")?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;

    resize_canvas(&canvas);

    let dpr = window.device_pixel_ratio();
    let width = canvas.width() as f64 / dpr;
    let height = canvas.height() as f64 / dpr;

    // Initialize Lumina
    let app = LuminaApp::create("lumina-canvas").await?;
    web_sys::console::log_1(
        &format!("Lumina initialized: {}x{} @ {:.1}x DPR", width, height, dpr).into(),
    );

    // Create application state
    let state = Rc::new(RefCell::new(AppState::new(app)));

    // Set up resize handler
    {
        let canvas_clone = canvas.clone();
        let state_clone = state.clone();
        let resize_closure = Closure::<dyn Fn()>::new(move || {
            resize_canvas(&canvas_clone);
            // Trigger a resize on the Lumina app
            if let Ok(mut state) = state_clone.try_borrow_mut() {
                if let Err(error) = state.app.handle_resize() {
                    web_sys::console::error_1(&error);
                }
            }
        });

        // Store as window.luminaResize for the HTML resize handler
        js_sys::Reflect::set(&window, &"luminaResize".into(), resize_closure.as_ref())?;
        resize_closure.forget();
    }

    // Animation loop setup
    let state_clone = state.clone();
    let f: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> = Rc::new(RefCell::new(None));
    let g = f.clone();

    let mut last_time: Option<f64> = None;

    *g.borrow_mut() = Some(Closure::new(move |timestamp: f64| {
        // Calculate delta time
        let dt = match last_time {
            Some(last) => ((timestamp - last) / 1000.0) as f32,
            None => 0.0,
        };
        last_time = Some(timestamp);

        // Update and render
        let mut state = state_clone.borrow_mut();
        state.update(dt);
        state.render();

        // Schedule next frame
        let _ = request_animation_frame(f.borrow().as_ref().unwrap().as_ref().unchecked_ref());
    }));

    // Start the animation loop
    request_animation_frame(g.borrow().as_ref().unwrap().as_ref().unchecked_ref())?;
    std::mem::forget(g);

    Ok(())
}
