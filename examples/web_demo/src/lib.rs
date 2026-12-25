//! Lumina Dashboard Demo
//!
//! Demonstrates the hybrid HTML+Canvas architecture for web applications:
//! - HTML handles text, accessibility, and interactive layout
//! - Lumina renders GPU-accelerated backgrounds, bars, and `Shape::polyline`
//!   charts directly via `WebContext` + `Compositor` + `RenderRequest`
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

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use lumina::backend::web::WebContext;
use lumina::compositor::{Compositor, RenderRequest};
use lumina::{Color, JoinStyle, Quad, Shape, Style, request_animation_frame};

/// Color constants matching the HTML/CSS dashboard theme.
mod colors {
    use lumina::Color;

    pub const BG: wgpu::Color = wgpu::Color {
        r: 0.078,
        g: 0.078,
        b: 0.11,
        a: 1.0,
    };
    pub fn accent_green() -> Color {
        Color::srgba(0.302, 0.741, 0.455, 1.0)
    }
}

fn get_sidebar_width() -> f32 {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return 0.0;
    };
    if let Some(sidebar) = document.query_selector(".sidebar").ok().flatten() {
        let width = sidebar.get_bounding_client_rect().width() as f32;
        if width > 10.0 {
            return width;
        }
    }
    0.0
}

const CHART_POINTS: usize = 60;

struct AppState {
    web: WebContext,
    compositor: Compositor,
    time: f64,
    chart_data: Vec<f32>,
    frame_count: u32,
    last_fps_update: f64,
}

impl AppState {
    fn new(web: WebContext, compositor: Compositor) -> Self {
        let chart_data: Vec<f32> = (0..CHART_POINTS)
            .map(|i| {
                let t = i as f32 / CHART_POINTS as f32;
                0.5 + 0.3 * (t * 8.0).sin() + 0.1 * (t * 20.0).cos()
            })
            .collect();

        Self {
            web,
            compositor,
            time: 0.0,
            chart_data,
            frame_count: 0,
            last_fps_update: 0.0,
        }
    }

    fn handle_resize(&mut self) {
        self.web.handle_resize();
        let (pw, ph) = self.web.physical_size();
        self.compositor
            .set_scale_factor(self.web.render_scale() as f32);
        let _ = self
            .compositor
            .resize(self.web.device(), pw.max(1), ph.max(1));
    }

    fn update(&mut self, dt: f32) {
        self.time += f64::from(dt);
        self.frame_count += 1;

        if self.time - self.last_fps_update > 0.5 {
            let fps = (self.frame_count as f64 / (self.time - self.last_fps_update)).round() as u32;
            self.last_fps_update = self.time;
            self.frame_count = 0;

            if let Some(el) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.get_element_by_id("fps-value"))
            {
                el.set_text_content(Some(&fps.to_string()));
            }
        }

        for i in 0..CHART_POINTS - 1 {
            self.chart_data[i] = self.chart_data[i + 1];
        }
        let base = 0.5 + 0.2 * (self.time * 0.5).sin() as f32;
        let noise = ((self.time * 13.7).sin() * 0.1 + (self.time * 7.3).cos() * 0.05) as f32;
        self.chart_data[CHART_POINTS - 1] = (base + noise).clamp(0.1, 0.9);
    }

    fn render(&mut self) {
        let (w, h) = self.web.logical_size();
        let mut quads = Vec::with_capacity(CHART_POINTS + 24);

        // Background tint bands
        quads.push(
            Quad::new()
                .at(0.0, 0.0)
                .size(w, 150.0)
                .color(Color::srgba(0.10, 0.10, 0.14, 0.3)),
        );
        let sidebar_width = get_sidebar_width();
        if sidebar_width > 0.0 {
            quads.push(
                Quad::new()
                    .at(0.0, 0.0)
                    .size(sidebar_width, h)
                    .color(Color::srgba(0.06, 0.06, 0.08, 0.5)),
            );
        }

        self.append_chart_quads(&mut quads);

        let Ok(surface_texture) = self.web.get_current_texture() else {
            return;
        };
        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor {
                format: Some(self.web.render_format()),
                ..Default::default()
            });

        let mut encoder =
            self.web
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Web Demo Frame Encoder"),
                });

        let request = RenderRequest::new(&mut encoder, &view, &quads, colors::BG, self.time);
        if self
            .compositor
            .render(self.web.device(), self.web.queue(), request)
            .is_ok()
        {
            self.web.queue().submit(std::iter::once(encoder.finish()));
            self.web.queue().present(surface_texture);
        }
    }

    fn get_chart_area_bounds(&self) -> (f32, f32, f32, f32) {
        let Some(window) = web_sys::window() else {
            return (0.0, 0.0, 0.0, 0.0);
        };
        let Some(document) = window.document() else {
            return (0.0, 0.0, 0.0, 0.0);
        };
        let Some(element) = document.get_element_by_id("chart-area") else {
            return (0.0, 0.0, 0.0, 0.0);
        };

        let rect = element.get_bounding_client_rect();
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

        if let Some(panel) = document.query_selector(".chart-panel").ok().flatten() {
            let panel_rect = panel.get_bounding_client_rect();
            let panel_bottom = panel_rect.bottom() as f32 - 16.0;
            let panel_right = panel_rect.right() as f32 - 8.0;
            if panel_rect.width() > 50.0 && panel_rect.height() > 50.0 {
                if x + w > panel_right {
                    w = (panel_right - x).max(0.0);
                }
                if y + h > panel_bottom {
                    h = (panel_bottom - y).max(0.0);
                }
            }
        }

        let max_w = (viewport_w - x - 16.0).max(0.0);
        let max_h = (viewport_h - y - 60.0).max(0.0);
        (x, y, w.min(max_w), h.min(max_h))
    }

    fn append_chart_quads(&self, quads: &mut Vec<Quad>) {
        let (chart_x, chart_y, chart_w, chart_h) = self.get_chart_area_bounds();
        if chart_w < 100.0 || chart_h < 50.0 {
            return;
        }

        let padding_x = 24.0;
        let padding_y = 20.0;
        let x = chart_x + padding_x;
        let y = chart_y + padding_y;
        let w = chart_w - padding_x * 2.0;
        let h = chart_h - padding_y * 2.0;
        if w < 50.0 || h < 30.0 {
            return;
        }

        // Grid lines
        let grid_color = Color::srgba(0.3, 0.3, 0.35, 0.15);
        for i in 0..=4 {
            let line_y = y + (i as f32 / 4.0) * h;
            quads.push(Quad::new().at(x, line_y).size(w, 1.0).color(grid_color));
        }
        for i in 0..=6 {
            let line_x = x + (i as f32 / 6.0) * w;
            quads.push(Quad::new().at(line_x, y).size(1.0, h).color(grid_color));
        }

        // Area fill bars
        let inset = 4.0;
        let inner_w = w - inset * 2.0;
        let inner_x = x + inset;
        let bar_w = inner_w / CHART_POINTS as f32;
        for (i, &value) in self.chart_data.iter().enumerate() {
            let bar_x = inner_x + i as f32 * bar_w;
            let bar_h = value * h;
            let bar_y = y + h - bar_h;
            quads.push(
                Quad::new()
                    .at(bar_x, bar_y)
                    .size(bar_w + 1.0, bar_h)
                    .color(colors::accent_green().with_alpha(0.15 * value)),
            );
        }

        // Single GPU polyline quad for the live signal curve
        let poly_points: Vec<(f32, f32)> = self
            .chart_data
            .iter()
            .enumerate()
            .map(|(i, &val)| {
                let u = i as f32 / (CHART_POINTS - 1) as f32;
                let v = (1.0 - val).clamp(0.0, 1.0);
                (u, v)
            })
            .collect();
        if let Ok(poly_shape) = Shape::polyline(&poly_points, 2.5, JoinStyle::Round) {
            quads.push(
                Quad::new().at(inner_x, y).size(inner_w, h).with_style(
                    Style::new()
                        .shape(poly_shape)
                        .background(colors::accent_green()),
                ),
            );
        }

        // Milestone markers
        let point_spacing = inner_w / (CHART_POINTS as f32 - 1.0);
        for (i, &value) in self.chart_data.iter().enumerate() {
            if i % 5 == 0 && i != CHART_POINTS - 1 {
                let px = inner_x + i as f32 * point_spacing;
                let py = y + h - value * h;
                let dot = 4.0;
                quads.push(
                    Quad::new()
                        .at(px - dot / 2.0, py - dot / 2.0)
                        .size(dot, dot)
                        .corner_radius(dot / 2.0)
                        .color(colors::accent_green()),
                );
            }
        }

        // Pulsing latest-sample indicator
        let current_value = self.chart_data[CHART_POINTS - 1];
        let px = x + w - 8.0;
        let py = y + h - current_value * h;
        let pulse = (self.time * 3.0).sin() as f32 * 0.3 + 0.7;
        let ring = 14.0 * pulse;
        quads.push(
            Quad::new()
                .at(px - ring / 2.0, py - ring / 2.0)
                .size(ring, ring)
                .corner_radius(ring / 2.0)
                .color(colors::accent_green().with_alpha(0.35 * pulse))
                .shadow(10.0, colors::accent_green().with_alpha(0.45), [0.0, 0.0]),
        );
    }
}

fn resize_canvas(canvas: &web_sys::HtmlCanvasElement) {
    let Some(window) = web_sys::window() else {
        return;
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

#[wasm_bindgen(start)]
pub async fn main() -> Result<(), JsValue> {
    console_error_panic_hook::set_once();

    let window = web_sys::window().ok_or("No window")?;
    let document = window.document().ok_or("No document")?;
    let canvas = document
        .get_element_by_id("lumina-canvas")
        .ok_or("Canvas not found")?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;

    resize_canvas(&canvas);

    let web = WebContext::from_canvas_id("lumina-canvas")
        .await
        .map_err(|e| JsValue::from_str(&e.to_string()))?;

    let (pw, ph) = web.physical_size();
    let scale = web.render_scale() as f32;
    let compositor = Compositor::new(
        web.device_arc(),
        web.queue_arc(),
        pw,
        ph,
        web.render_format(),
        scale,
    )
    .map_err(|e| JsValue::from_str(&e.to_string()))?;

    let state = Rc::new(RefCell::new(AppState::new(web, compositor)));

    {
        let canvas_clone = canvas.clone();
        let state_clone = state.clone();
        let resize_closure = Closure::<dyn Fn()>::new(move || {
            resize_canvas(&canvas_clone);
            if let Ok(mut state) = state_clone.try_borrow_mut() {
                state.handle_resize();
            }
        });
        js_sys::Reflect::set(&window, &"luminaResize".into(), resize_closure.as_ref())?;
        resize_closure.forget();
    }

    let state_clone = state.clone();
    let raf_cell: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> = Rc::new(RefCell::new(None));
    let raf_outer = raf_cell.clone();
    let mut last_time: Option<f64> = None;

    *raf_outer.borrow_mut() = Some(Closure::new(move |timestamp: f64| {
        let dt = match last_time {
            Some(last) => ((timestamp - last) / 1000.0) as f32,
            None => 0.0,
        };
        last_time = Some(timestamp);

        let mut st = state_clone.borrow_mut();
        st.update(dt);
        st.render();

        if let Some(cb) = raf_cell.borrow().as_ref() {
            let _ = request_animation_frame(cb.as_ref().unchecked_ref());
        }
    }));

    if let Some(cb) = raf_outer.borrow().as_ref() {
        request_animation_frame(cb.as_ref().unchecked_ref())?;
    }
    std::mem::forget(raf_outer);

    Ok(())
}
