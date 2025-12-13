//! Lumina Web Demo
//!
//! A demonstration of Lumina running in the browser via WASM,
//! showcasing an app-like layout with animated elements.
//!
//! # Building
//!
//! ## With trunk (for development with hot-reload):
//! ```bash
//! trunk serve
//! ```
//!
//! ## With wasm-pack (for npm packages):
//! ```bash
//! wasm-pack build --target web
//! ```

#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use lumina::web::{request_animation_frame, LuminaApp};

// Color palette - dark theme (f32 for quad colors)
mod colors {
    // Background color (f64 for end_frame clear)
    pub const BG_DARK: (f64, f64, f64) = (0.08, 0.08, 0.11);

    // Accent/UI colors (f32 for quad rendering)
    pub const ACCENT_F32: (f32, f32, f32) = (0.35, 0.55, 1.0);
    pub const SUCCESS_F32: (f32, f32, f32) = (0.30, 0.75, 0.50);
    pub const WARNING_F32: (f32, f32, f32) = (0.95, 0.70, 0.25);
    pub const ERROR_F32: (f32, f32, f32) = (0.90, 0.35, 0.40);
}

// Layout constants (f32 for quad positioning)
const SIDEBAR_WIDTH: f32 = 240.0;
const HEADER_HEIGHT: f32 = 56.0;
const PADDING: f32 = 16.0;
const CARD_GAP: f32 = 12.0;

/// Entry point for the WASM module.
#[wasm_bindgen(start)]
pub async fn main() -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    web_sys::console::log_1(&"Lumina Web Demo starting...".into());

    let window = web_sys::window().ok_or("No window")?;
    let document = window.document().ok_or("No document")?;

    let canvas = document
        .get_element_by_id("lumina-canvas")
        .ok_or("Canvas not found")?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;

    let width = window.inner_width()?.as_f64().unwrap_or(800.0) as u32;
    let height = window.inner_height()?.as_f64().unwrap_or(600.0) as u32;
    let dpr = window.device_pixel_ratio();

    canvas.set_width((width as f64 * dpr) as u32);
    canvas.set_height((height as f64 * dpr) as u32);

    let app = LuminaApp::create("lumina-canvas").await?;
    web_sys::console::log_1(&format!("Lumina initialized: {}x{}", width, height).into());

    let app = Rc::new(RefCell::new(app));
    let app_clone = app.clone();

    let f: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> = Rc::new(RefCell::new(None));
    let g = f.clone();

    let mut last_time: Option<f64> = None;

    *g.borrow_mut() = Some(Closure::new(move |timestamp: f64| {
        let dt = match last_time {
            Some(last) => (timestamp - last) / 1000.0,
            None => 0.0,
        };
        last_time = Some(timestamp);

        let mut app = app_clone.borrow_mut();
        app.advance_time(dt as f32);

        let time = app.time();
        let w = app.logical_width();
        let h = app.logical_height();

        // Begin batch rendering
        app.begin_frame();

        // Render background
        render_background(&mut app, w);

        // Render sidebar
        render_sidebar(&mut app, time, h);

        // Render header
        render_header(&mut app, w);

        // Render main content area
        let content_x = SIDEBAR_WIDTH;
        let content_y = HEADER_HEIGHT;
        let content_w = w - SIDEBAR_WIDTH;
        let content_h = h - HEADER_HEIGHT;

        render_main_content(&mut app, time, content_x, content_y, content_w, content_h);

        // End frame and present with background color
        let (bg_r, bg_g, bg_b) = colors::BG_DARK;
        let _ = app.end_frame(bg_r, bg_g, bg_b);

        app.update_fps();

        let _ = request_animation_frame(f.borrow().as_ref().unwrap().as_ref().unchecked_ref());
    }));

    request_animation_frame(g.borrow().as_ref().unwrap().as_ref().unchecked_ref())?;
    std::mem::forget(g);

    Ok(())
}

fn render_background(app: &mut LuminaApp, w: f32) {
    // Subtle gradient overlay at top
    app.draw_rect(0.0, 0.0, w, 200.0, 0.12, 0.12, 0.18, 0.3);
}

fn render_sidebar(app: &mut LuminaApp, time: f32, height: f32) {
    // Sidebar background
    app.draw_styled_rect(
        0.0, 0.0, SIDEBAR_WIDTH, height,
        0.10, 0.10, 0.14, 1.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0,
    );

    // Right border
    app.draw_rect(
        SIDEBAR_WIDTH - 1.0, 0.0, 1.0, height,
        0.2, 0.2, 0.25, 1.0,
    );

    // Logo area
    let logo_pulse = (time * 2.0).sin() * 0.1 + 0.9;
    let (acc_r, acc_g, acc_b) = colors::ACCENT_F32;
    app.draw_styled_rect(
        PADDING, PADDING, 40.0 * logo_pulse, 40.0 * logo_pulse,
        acc_r, acc_g, acc_b, 1.0,
        8.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        12.0, 2.0, 4.0,
    );

    // App name placeholder
    app.draw_rect(
        PADDING + 52.0, PADDING + 8.0, 100.0, 12.0,
        0.9, 0.9, 0.95, 1.0,
    );
    app.draw_rect(
        PADDING + 52.0, PADDING + 26.0, 70.0, 8.0,
        0.5, 0.5, 0.6, 0.6,
    );

    // Navigation items
    let nav_items = [true, false, false, false, false];

    let nav_start_y = 100.0_f32;
    for (i, is_active) in nav_items.iter().enumerate() {
        let y = nav_start_y + (i as f32) * 44.0;

        if *is_active {
            // Active item background
            app.draw_styled_rect(
                8.0, y, SIDEBAR_WIDTH - 16.0, 40.0,
                acc_r * 0.2, acc_g * 0.2, acc_b * 0.2, 1.0,
                8.0, 0.0, 0.0, 0.0, 0.0, 0.0,
                0.0, 0.0, 0.0,
            );
            // Active indicator
            app.draw_styled_rect(
                0.0, y + 8.0, 3.0, 24.0,
                acc_r, acc_g, acc_b, 1.0,
                0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
                0.0, 0.0, 0.0,
            );
        }

        // Icon placeholder
        let icon_alpha = if *is_active { 1.0 } else { 0.5 };
        app.draw_styled_rect(
            PADDING + 8.0, y + 10.0, 20.0, 20.0,
            0.7, 0.7, 0.8, icon_alpha,
            4.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0,
        );

        // Text placeholder
        let text_alpha = if *is_active { 1.0 } else { 0.6 };
        app.draw_rect(
            PADDING + 40.0, y + 14.0, 80.0, 12.0,
            0.8, 0.8, 0.85, text_alpha,
        );
    }

    // Bottom user section
    let user_y = height - 70.0;
    app.draw_rect(8.0, user_y - 1.0, SIDEBAR_WIDTH - 16.0, 1.0, 0.2, 0.2, 0.25, 1.0);

    // User avatar
    app.draw_styled_rect(
        PADDING, user_y + PADDING, 36.0, 36.0,
        0.5, 0.6, 0.7, 1.0,
        18.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0,
    );

    // User name placeholder
    app.draw_rect(PADDING + 48.0, user_y + PADDING + 6.0, 90.0, 10.0, 0.85, 0.85, 0.9, 1.0);
    app.draw_rect(PADDING + 48.0, user_y + PADDING + 22.0, 60.0, 8.0, 0.5, 0.5, 0.6, 0.6);
}

fn render_header(app: &mut LuminaApp, width: f32) {
    // Header background
    app.draw_rect(
        SIDEBAR_WIDTH, 0.0, width - SIDEBAR_WIDTH, HEADER_HEIGHT,
        0.09, 0.09, 0.12, 1.0,
    );

    // Bottom border
    app.draw_rect(
        SIDEBAR_WIDTH, HEADER_HEIGHT - 1.0, width - SIDEBAR_WIDTH, 1.0,
        0.18, 0.18, 0.22, 1.0,
    );

    // Page title placeholder
    app.draw_rect(
        SIDEBAR_WIDTH + PADDING * 2.0, 20.0, 140.0, 16.0,
        0.92, 0.92, 0.96, 1.0,
    );

    // Search bar
    let search_x = width - 300.0;
    app.draw_styled_rect(
        search_x, 12.0, 200.0, 32.0,
        0.12, 0.12, 0.16, 1.0,
        16.0,
        1.0, 0.22, 0.22, 0.28, 1.0,
        0.0, 0.0, 0.0,
    );

    // Notification bell
    app.draw_styled_rect(
        width - 80.0, 16.0, 24.0, 24.0,
        0.6, 0.6, 0.7, 0.8,
        6.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0,
    );

    // User avatar in header
    app.draw_styled_rect(
        width - 44.0, 12.0, 32.0, 32.0,
        0.5, 0.6, 0.7, 1.0,
        16.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0,
    );
}

fn render_main_content(app: &mut LuminaApp, time: f32, x: f32, y: f32, w: f32, h: f32) {
    let content_padding = PADDING * 2.0;

    // Stats cards row
    let stats_y = y + content_padding;
    let card_w = (w - content_padding * 2.0 - CARD_GAP * 3.0) / 4.0;
    render_stat_cards(app, time, x + content_padding, stats_y, card_w);

    // Main content grid
    let grid_y = stats_y + 100.0 + PADDING;
    let grid_h = h - (grid_y - y) - content_padding;

    // Left panel - Visualization area with animated elements
    let viz_w = (w - content_padding * 2.0 - CARD_GAP) * 0.6;
    render_visualization_panel(app, time, x + content_padding, grid_y, viz_w, grid_h);

    // Right panel - Activity feed
    let feed_x = x + content_padding + viz_w + CARD_GAP;
    let feed_w = w - content_padding * 2.0 - viz_w - CARD_GAP;
    render_activity_panel(app, time, feed_x, grid_y, feed_w, grid_h);
}

fn render_stat_cards(app: &mut LuminaApp, time: f32, x: f32, y: f32, card_w: f32) {
    let stats: [(f32, f32, f32, f32); 4] = [
        (colors::ACCENT_F32.0, colors::ACCENT_F32.1, colors::ACCENT_F32.2, 0.8),
        (colors::SUCCESS_F32.0, colors::SUCCESS_F32.1, colors::SUCCESS_F32.2, 0.6),
        (colors::WARNING_F32.0, colors::WARNING_F32.1, colors::WARNING_F32.2, 0.4),
        (colors::ERROR_F32.0, colors::ERROR_F32.1, colors::ERROR_F32.2, 0.2),
    ];

    // Card colors (f32)
    let card_r: f32 = 0.14;
    let card_g: f32 = 0.14;
    let card_b: f32 = 0.19;

    for (i, (r, g, b, progress)) in stats.iter().enumerate() {
        let card_x = x + (i as f32) * (card_w + CARD_GAP);

        // Card background
        app.draw_styled_rect(
            card_x, y, card_w, 88.0,
            card_r, card_g, card_b, 1.0,
            12.0,
            1.0, 0.18, 0.18, 0.22, 1.0,
            8.0, 2.0, 4.0,
        );

        // Colored accent line at top
        app.draw_styled_rect(
            card_x + 12.0, y + 12.0, 4.0, 24.0,
            *r, *g, *b, 1.0,
            2.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0,
        );

        // Value placeholder (animated)
        let pulse = (time * 1.5 + i as f32 * 0.5).sin() * 0.05 + 1.0;
        app.draw_rect(
            card_x + 28.0, y + 14.0, 60.0 * pulse, 18.0,
            0.95, 0.95, 0.98, 1.0,
        );

        // Label placeholder
        app.draw_rect(
            card_x + 28.0, y + 38.0, 50.0, 10.0,
            0.5, 0.5, 0.6, 0.7,
        );

        // Progress bar background
        app.draw_styled_rect(
            card_x + 12.0, y + 64.0, card_w - 24.0, 6.0,
            0.2, 0.2, 0.25, 1.0,
            3.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0,
        );

        // Progress bar fill (animated)
        let animated_progress = progress * ((time * 0.5).sin() * 0.1 + 0.95);
        app.draw_styled_rect(
            card_x + 12.0, y + 64.0, (card_w - 24.0) * animated_progress, 6.0,
            *r, *g, *b, 1.0,
            3.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0,
        );
    }
}

fn render_visualization_panel(app: &mut LuminaApp, time: f32, x: f32, y: f32, w: f32, h: f32) {
    // Card colors (f32)
    let card_r: f32 = 0.14;
    let card_g: f32 = 0.14;
    let card_b: f32 = 0.19;

    // Panel background
    app.draw_styled_rect(
        x, y, w, h,
        card_r, card_g, card_b, 1.0,
        12.0,
        1.0, 0.18, 0.18, 0.22, 1.0,
        12.0, 2.0, 6.0,
    );

    // Panel title
    app.draw_rect(x + PADDING, y + PADDING, 120.0, 14.0, 0.9, 0.9, 0.95, 1.0);

    // Animated visualization area
    let viz_x = x + PADDING;
    let viz_y = y + PADDING + 30.0;
    let viz_w = w - PADDING * 2.0;
    let viz_h = h - PADDING * 2.0 - 30.0;

    // Center point for orbital animation
    let center_x = viz_x + viz_w / 2.0;
    let center_y = viz_y + viz_h / 2.0;

    // Orbiting cards
    let orbit_count = 6;
    let orbit_radius = (viz_w.min(viz_h) / 2.0 - 60.0).max(80.0);

    for i in 0..orbit_count {
        let angle = time * 0.4 + (i as f32) * std::f32::consts::TAU / (orbit_count as f32);
        let orbit_x = center_x + angle.cos() * orbit_radius;
        let orbit_y = center_y + angle.sin() * orbit_radius * 0.6; // Elliptical

        // Depth-based sizing (cards in back are smaller)
        let depth = (angle.sin() + 1.0) / 2.0;
        let card_size = 50.0 + depth * 20.0;
        let alpha = 0.6 + depth * 0.4;

        // Color based on position
        let hue = (i as f32) / (orbit_count as f32);
        let (r, g, b) = hsv_to_rgb(hue, 0.6, 0.9);

        app.draw_styled_rect(
            orbit_x - card_size / 2.0,
            orbit_y - card_size / 2.0,
            card_size, card_size,
            r, g, b, alpha,
            10.0,
            2.0, 1.0, 1.0, 1.0, 0.2,
            16.0 * depth, 4.0 * depth, 8.0 * depth,
        );
    }

    // Center element (pulsing)
    let pulse = (time * 2.0).sin() * 0.15 + 1.0;
    let center_size = 70.0 * pulse;
    let (acc_r, acc_g, acc_b) = colors::ACCENT_F32;
    app.draw_styled_rect(
        center_x - center_size / 2.0,
        center_y - center_size / 2.0,
        center_size, center_size,
        acc_r, acc_g, acc_b, 0.9,
        center_size / 2.0, // Circle
        3.0, 1.0, 1.0, 1.0, 0.4,
        24.0, 0.0, 8.0,
    );

    // Inner glow ring
    let ring_size = center_size * 0.6;
    app.draw_styled_rect(
        center_x - ring_size / 2.0,
        center_y - ring_size / 2.0,
        ring_size, ring_size,
        1.0, 1.0, 1.0, 0.3,
        ring_size / 2.0,
        0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0,
    );
}

fn render_activity_panel(app: &mut LuminaApp, time: f32, x: f32, y: f32, w: f32, h: f32) {
    // Card colors (f32)
    let card_r: f32 = 0.14;
    let card_g: f32 = 0.14;
    let card_b: f32 = 0.19;

    // Panel background
    app.draw_styled_rect(
        x, y, w, h,
        card_r, card_g, card_b, 1.0,
        12.0,
        1.0, 0.18, 0.18, 0.22, 1.0,
        12.0, 2.0, 6.0,
    );

    // Panel title
    app.draw_rect(x + PADDING, y + PADDING, 100.0, 14.0, 0.9, 0.9, 0.95, 1.0);

    // Activity items
    let item_h: f32 = 60.0;
    let items_y = y + PADDING + 36.0;
    let num_items = ((h - PADDING * 2.0 - 36.0) / (item_h + 8.0)) as i32;

    let status_colors = [colors::SUCCESS_F32, colors::ACCENT_F32, colors::WARNING_F32, colors::ERROR_F32];

    for i in 0..num_items.min(8) {
        let item_y = items_y + (i as f32) * (item_h + 8.0);

        // Item background with subtle animation
        let hover_offset = ((time * 2.0 + i as f32 * 0.3).sin() * 0.02).max(0.0);
        app.draw_styled_rect(
            x + 8.0, item_y, w - 16.0, item_h,
            0.18 + hover_offset, 0.18 + hover_offset, 0.24 + hover_offset, 1.0,
            8.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0,
        );

        // Status indicator
        let (status_r, status_g, status_b) = status_colors[(i as usize) % status_colors.len()];
        app.draw_styled_rect(
            x + 16.0, item_y + 8.0, 8.0, 8.0,
            status_r, status_g, status_b, 1.0,
            4.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            4.0, 1.0, 2.0,
        );

        // Title placeholder
        let title_w = 80.0 + ((i * 17) % 60) as f32;
        app.draw_rect(
            x + 32.0, item_y + 8.0, title_w, 10.0,
            0.85, 0.85, 0.9, 1.0,
        );

        // Description placeholder
        app.draw_rect(
            x + 32.0, item_y + 24.0, w - 60.0, 8.0,
            0.5, 0.5, 0.6, 0.6,
        );

        // Timestamp placeholder
        app.draw_rect(
            x + 32.0, item_y + 40.0, 60.0, 8.0,
            0.4, 0.4, 0.5, 0.5,
        );
    }
}

/// Convert HSV to RGB color values (0.0 to 1.0 range).
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = h * 6.0;
    let i = h.floor();
    let f = h - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));

    match (i as i32) % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}
