//! Lumina Web Demo
//!
//! A simple demonstration of Lumina running in the browser via WASM.
//!
//! # Building
//!
//! ## With wasm-pack (recommended for npm packages):
//! ```bash
//! wasm-pack build --target web
//! ```
//!
//! ## With trunk (for development with hot-reload):
//! ```bash
//! trunk serve
//! ```
//!
//! # Features Demonstrated
//!
//! - WebGPU/WebGL2 rendering in browser
//! - Animated rectangles with shadows and rounded corners
//! - HiDPI display support
//! - FPS counter
//! - requestAnimationFrame integration

#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

// Import from lumina's web module (only available on wasm32)
use lumina::web::{request_animation_frame, LuminaApp};

/// Entry point for the WASM module.
///
/// This is called automatically when the WASM module is loaded.
#[wasm_bindgen(start)]
pub async fn main() -> Result<(), JsValue> {
    // Set up better panic messages in the browser console
    console_error_panic_hook::set_once();

    // Log startup
    web_sys::console::log_1(&"Lumina Web Demo starting...".into());

    // Get the canvas element and set its size to fill the window
    let window = web_sys::window().ok_or("No window")?;
    let document = window.document().ok_or("No document")?;

    let canvas = document
        .get_element_by_id("lumina-canvas")
        .ok_or("Canvas not found")?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;

    // Set canvas size to window size
    let width = window.inner_width()?.as_f64().unwrap_or(800.0) as u32;
    let height = window.inner_height()?.as_f64().unwrap_or(600.0) as u32;
    let dpr = window.device_pixel_ratio();

    canvas.set_width((width as f64 * dpr) as u32);
    canvas.set_height((height as f64 * dpr) as u32);

    // Create the Lumina app
    let app = LuminaApp::create("lumina-canvas").await?;

    web_sys::console::log_1(&format!("Lumina initialized: {}x{} @ {}x DPR", width, height, dpr).into());

    // Wrap app in Rc<RefCell> for the animation loop closure
    let app = Rc::new(RefCell::new(app));
    let app_clone = app.clone();

    // Create the animation loop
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

        // Get mutable access to the app
        let mut app = app_clone.borrow_mut();

        // Advance animation time
        app.advance_time(dt);

        // Get current time for animation
        let time = app.time();

        // Calculate animated positions
        let center_x = app.logical_width() / 2.0;
        let center_y = app.logical_height() / 2.0;

        // Orbiting card positions
        let card_count = 5;
        let orbit_radius = 150.0;

        // Render background
        let _ = app.render_clear(0.08, 0.08, 0.12);

        // Render animated cards
        for i in 0..card_count {
            let angle = time * 0.5 + (i as f32) * std::f32::consts::TAU / (card_count as f32);
            let x = center_x + angle.cos() * orbit_radius - 60.0;
            let y = center_y + angle.sin() * orbit_radius - 40.0;

            // Color based on card index
            let hue = (i as f32) / (card_count as f32);
            let (r, g, b) = hsv_to_rgb(hue, 0.7, 0.9);

            // Render styled rectangle
            let _ = app.render_styled_rect(
                x, y, 120.0, 80.0,  // position and size
                r, g, b, 1.0,       // fill color
                12.0,               // corner radius
                2.0,                // border width
                1.0, 1.0, 1.0, 0.3, // border color (white, semi-transparent)
                20.0,               // shadow blur
                4.0, 8.0,           // shadow offset
                0.08, 0.08, 0.12,   // background color (for clearing)
            );
        }

        // Render center card
        let pulse = (time * 2.0).sin() * 0.1 + 0.9;
        let size = 100.0 * pulse;
        let _ = app.render_styled_rect(
            center_x - size / 2.0,
            center_y - size / 2.0,
            size, size,
            0.95, 0.95, 0.98, 1.0,  // near-white fill
            16.0,                    // corner radius
            3.0,                     // border width
            0.4, 0.6, 1.0, 1.0,     // blue border
            30.0,                    // shadow blur
            0.0, 12.0,              // shadow offset
            0.08, 0.08, 0.12,       // background
        );

        // Update FPS counter
        app.update_fps();

        // Log FPS every ~60 frames
        if (timestamp as u32) % 1000 < 17 {
            web_sys::console::log_1(&format!("FPS: {:.1}", app.fps()).into());
        }

        // Request next frame
        let _ = request_animation_frame(f.borrow().as_ref().unwrap().as_ref().unchecked_ref());
    }));

    // Start the animation loop
    request_animation_frame(g.borrow().as_ref().unwrap().as_ref().unchecked_ref())?;

    // Keep the closure alive
    // Note: In a real app, you'd store this handle and clean up properly
    std::mem::forget(g);

    Ok(())
}

/// Convert HSV to RGB color values.
///
/// All values are in the range 0.0 to 1.0.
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
