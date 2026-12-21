//! JavaScript interop bridge for state updates and app lifecycle.
//!
//! This module provides the main entry points for JavaScript applications
//! to interact with Lumina's rendering and state management systems.
//!
//! # Animation Loop Example
//!
//! ```javascript
//! const app = await LuminaApp.create("my-canvas");
//!
//! let lastTime = 0;
//! function animate(timestamp) {
//!     // Calculate delta time
//!     const dt = lastTime ? (timestamp - lastTime) / 1000 : 0;
//!     lastTime = timestamp;
//!
//!     // Advance time for animations
//!     app.advance_time(dt);
//!
//!     // Render a rectangle that moves based on time
//!     const x = 100 + Math.sin(app.time()) * 50;
//!     app.render_rect(x, 100, 200, 100, 1.0, 0.5, 0.2, 1.0, 0.1, 0.1, 0.2);
//!
//!     // Update FPS tracking
//!     app.update_fps();
//!
//!     // Request next frame
//!     requestAnimationFrame(animate);
//! }
//! requestAnimationFrame(animate);
//! ```

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::api::design::{Radius, Space};
use crate::api::{AlignItems, Color, JustifyContent, Quad, Signal, View};
use crate::backend::web::WebContext;
use crate::compositor::{Compositor, RenderRequest};
use crate::layout::ViewTree;
#[cfg(feature = "text")]
use cosmic_text::Buffer;

/// Stored closure for event listeners (prevents dropping)
type JsonEventClosure = Closure<dyn FnMut(web_sys::MouseEvent)>;

/// Request an animation frame callback.
///
/// This is a convenience wrapper around `window.requestAnimationFrame()`.
/// Returns the frame request ID which can be used with `cancel_animation_frame()`.
///
/// # Arguments
///
/// * `callback` - JavaScript function to call on the next frame
///
/// # JavaScript Example
///
/// ```javascript
/// function animate(timestamp) {
///     // ... render ...
///     lumina.request_animation_frame(animate);
/// }
/// lumina.request_animation_frame(animate);
/// ```
#[wasm_bindgen]
pub fn request_animation_frame(callback: &js_sys::Function) -> Result<i32, JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("No window available"))?;
    window.request_animation_frame(callback)
}

/// Cancel a pending animation frame request.
///
/// # Arguments
///
/// * `id` - The frame request ID returned by `request_animation_frame()`
#[wasm_bindgen]
pub fn cancel_animation_frame(id: i32) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("No window available"))?;
    window.cancel_animation_frame(id)
}

/// Get the current high-resolution timestamp in milliseconds.
///
/// Uses `performance.now()` for precise timing.
#[wasm_bindgen]
pub fn now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or(0.0)
}

/// Lumina application instance exposed to JavaScript.
///
/// This is the main entry point for web applications using Lumina.
/// Create one per canvas element.
///
/// # JavaScript Example
///
/// ```javascript
/// const app = await LuminaApp.create("my-canvas");
/// app.render();
/// console.log(`FPS: ${app.fps()}`);
/// ```
#[wasm_bindgen]
pub struct LuminaApp {
    context: WebContext,
    compositor: Compositor,
    signals: HashMap<String, SignalHandle>,
    fps_counter: crate::web_interop::FpsCounter,
    time: f64,
    /// Pending quads for batch rendering
    pending_quads: Vec<Quad>,
    /// Text buffers stored by ID for hit-testing and rendering
    #[cfg(feature = "text")]
    text_buffers: HashMap<u32, Buffer>,
    /// Next text buffer ID
    #[cfg(feature = "text")]
    next_buffer_id: u32,
    /// Late-latching cursor position for cursor-relative effects
    cursor: crate::CursorPosition,
    /// Stored mousemove closure (prevents garbage collection)
    #[allow(dead_code)]
    mousemove_closure: Option<JsonEventClosure>,
    /// Notes a change to a display preference; read again before the next
    /// frame. The page's own animation loop draws, so it wakes nothing.
    preferences: Option<crate::web::preferences::PreferenceWatcher>,
    /// Fidelity report from the most recently rendered frame.
    last_fidelity: crate::compositor::FidelityReport,
}

/// Internal handle for different signal types.
enum SignalHandle {
    Number(Rc<RefCell<Signal<f64>>>),
    String(Rc<RefCell<Signal<String>>>),
    Bool(Rc<RefCell<Signal<bool>>>),
}

#[wasm_bindgen]
impl LuminaApp {
    /// Create a new Lumina app attached to a canvas element.
    ///
    /// # Arguments
    ///
    /// * `canvas_id` - The DOM ID of the canvas element
    ///
    /// # Errors
    ///
    /// Returns an error if the canvas is not found or GPU initialization fails.
    ///
    /// # JavaScript Example
    ///
    /// ```javascript
    /// const app = await LuminaApp.create("my-canvas");
    /// ```
    #[wasm_bindgen]
    pub async fn create(canvas_id: &str) -> Result<LuminaApp, JsValue> {
        // Set up better panic messages in the browser console
        console_error_panic_hook::set_once();

        let context = WebContext::from_canvas_id(canvas_id)
            .await
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        // Create and initialize compositor with pre-warmed pipelines
        let (width, height) = context.physical_size();
        let scale_factor = context.render_scale() as f32;
        let mut compositor = Compositor::new(
            context.device_arc(),
            context.queue_arc(),
            width,
            height,
            context.render_format(),
            scale_factor,
        )
        .map_err(|e| wasm_bindgen::JsValue::from_str(&e.to_string()))?;

        compositor.set_preferences(crate::SystemPreferences::detect());

        // Set up automatic cursor tracking via mousemove listener
        let cursor = crate::CursorPosition::new();
        let cursor_clone = cursor.clone();
        let mousemove_closure = Closure::wrap(Box::new(move |event: web_sys::MouseEvent| {
            // offsetX/offsetY are in CSS pixels (logical), which is what we want
            cursor_clone.update(event.offset_x() as f32, event.offset_y() as f32);
        }) as Box<dyn FnMut(web_sys::MouseEvent)>);

        // Attach listener to canvas
        context
            .canvas()
            .add_event_listener_with_callback(
                "mousemove",
                mousemove_closure.as_ref().unchecked_ref(),
            )
            .map_err(|e| {
                JsValue::from_str(&format!("Failed to attach mousemove listener: {:?}", e))
            })?;

        Ok(Self {
            context,
            compositor,
            signals: HashMap::new(),
            fps_counter: crate::web_interop::FpsCounter::new(),
            time: 0.0,
            pending_quads: Vec::with_capacity(1000),
            #[cfg(feature = "text")]
            text_buffers: HashMap::new(),
            cursor,
            #[cfg(feature = "text")]
            next_buffer_id: 1,
            mousemove_closure: Some(mousemove_closure),
            preferences: crate::web::preferences::PreferenceWatcher::new(|| {}),
            last_fidelity: crate::compositor::FidelityReport::default(),
        })
    }

    /// Register a number signal with the app.
    ///
    /// Registered signals can be used to drive reactive UI updates.
    /// Retrieve values later with `get_number_signal()`.
    #[wasm_bindgen]
    pub fn register_number_signal(&mut self, name: &str, signal: &NumberSignal) {
        self.signals
            .insert(name.to_string(), SignalHandle::Number(signal.inner.clone()));
    }

    /// Get the value of a registered number signal.
    ///
    /// Returns `None` if the signal doesn't exist or isn't a number signal.
    #[wasm_bindgen]
    pub fn get_number_signal(&self, name: &str) -> Option<f64> {
        match self.signals.get(name) {
            Some(SignalHandle::Number(signal)) => Some(signal.borrow().get()),
            _ => None,
        }
    }

    /// Register a string signal with the app.
    ///
    /// Retrieve values later with `get_string_signal()`.
    #[wasm_bindgen]
    pub fn register_string_signal(&mut self, name: &str, signal: &StringSignal) {
        self.signals
            .insert(name.to_string(), SignalHandle::String(signal.inner.clone()));
    }

    /// Get the value of a registered string signal.
    ///
    /// Returns `None` if the signal doesn't exist or isn't a string signal.
    #[wasm_bindgen]
    pub fn get_string_signal(&self, name: &str) -> Option<String> {
        match self.signals.get(name) {
            Some(SignalHandle::String(signal)) => Some(signal.borrow().get()),
            _ => None,
        }
    }

    /// Register a bool signal with the app.
    ///
    /// Retrieve values later with `get_bool_signal()`.
    #[wasm_bindgen]
    pub fn register_bool_signal(&mut self, name: &str, signal: &BoolSignal) {
        self.signals
            .insert(name.to_string(), SignalHandle::Bool(signal.inner.clone()));
    }

    /// Get the value of a registered bool signal.
    ///
    /// Returns `None` if the signal doesn't exist or isn't a bool signal.
    #[wasm_bindgen]
    pub fn get_bool_signal(&self, name: &str) -> Option<bool> {
        match self.signals.get(name) {
            Some(SignalHandle::Bool(signal)) => Some(signal.borrow().get()),
            _ => None,
        }
    }

    /// Handle canvas resize.
    ///
    /// Call this when the canvas size changes (e.g., on window resize). A
    /// canvas longer than the device's largest texture renders smaller,
    /// scaled by the browser to its CSS box.
    ///
    /// # Errors
    ///
    /// Throws when the fitted canvas is still refused, which only a fault in
    /// the fit can cause.
    #[wasm_bindgen]
    pub fn handle_resize(&mut self) -> Result<(), JsValue> {
        self.context.handle_resize();

        let (width, height) = self.context.physical_size();
        self.compositor
            .resize(self.context.device(), width, height)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        // The canvas's pixels per CSS pixel change with the device pixel
        // ratio and with a fit.
        self.compositor
            .set_scale_factor(self.context.render_scale() as f32);
        Ok(())
    }

    /// Resize the canvas to fill its container.
    ///
    /// # Arguments
    ///
    /// * `logical_width` - Width in CSS pixels
    /// * `logical_height` - Height in CSS pixels
    ///
    /// # Errors
    ///
    /// Throws as [`handle_resize`](Self::handle_resize) does.
    #[wasm_bindgen]
    pub fn resize_to_logical(
        &mut self,
        logical_width: u32,
        logical_height: u32,
    ) -> Result<(), JsValue> {
        self.context
            .resize_to_logical(logical_width, logical_height);
        self.handle_resize()
    }

    /// Get the current frames per second.
    #[wasm_bindgen]
    pub fn fps(&self) -> f64 {
        self.fps_counter.fps()
    }

    /// Get the device pixel ratio.
    #[wasm_bindgen]
    pub fn device_pixel_ratio(&self) -> f64 {
        self.context.device_pixel_ratio()
    }

    /// Manually update cursor position for late-latching effects.
    ///
    /// Note: Cursor tracking is automatic - a mousemove listener is attached
    /// to the canvas during creation. This method is only needed if you want
    /// to override the automatic tracking or inject synthetic cursor positions.
    ///
    /// Coordinates should be in logical pixels (CSS pixels, not physical pixels).
    #[wasm_bindgen]
    pub fn update_cursor(&self, x: f32, y: f32) {
        self.cursor.update(x, y);
    }

    /// Get canvas width in physical pixels.
    #[wasm_bindgen]
    pub fn width(&self) -> u32 {
        self.context.physical_size().0
    }

    /// Get canvas height in physical pixels.
    #[wasm_bindgen]
    pub fn height(&self) -> u32 {
        self.context.physical_size().1
    }

    /// Get canvas width in logical (CSS) pixels.
    #[wasm_bindgen]
    pub fn logical_width(&self) -> f32 {
        self.context.logical_size().0
    }

    /// Get canvas height in logical (CSS) pixels.
    #[wasm_bindgen]
    pub fn logical_height(&self) -> f32 {
        self.context.logical_size().1
    }

    /// Update FPS calculation (call once per frame).
    #[wasm_bindgen]
    pub fn update_fps(&mut self) {
        let now = self.context.performance_now();
        self.fps_counter.update(now);
    }

    /// Render a frame with a clear color.
    ///
    /// This is the simplest render method - it clears the canvas to the
    /// specified color. Use this to verify the rendering pipeline works.
    ///
    /// # Arguments
    ///
    /// * `r` - Red component (0.0-1.0)
    /// * `g` - Green component (0.0-1.0)
    /// * `b` - Blue component (0.0-1.0)
    ///
    /// # JavaScript Example
    ///
    /// ```javascript
    /// // Clear to dark blue
    /// app.render_clear(0.1, 0.1, 0.2);
    /// ```
    #[wasm_bindgen]
    pub fn render_clear(&mut self, r: f64, g: f64, b: f64) -> Result<(), JsValue> {
        self.render_internal(&[], r, g, b)
    }

    /// Render a frame with a single colored rectangle.
    ///
    /// Renders one quad with the specified position, size, and color.
    /// All coordinates are in logical (CSS) pixels.
    ///
    /// # Arguments
    ///
    /// * `x` - X position in logical pixels
    /// * `y` - Y position in logical pixels
    /// * `width` - Width in logical pixels
    /// * `height` - Height in logical pixels
    /// * `r`, `g`, `b`, `a` - Color components (0.0-1.0)
    /// * `bg_r`, `bg_g`, `bg_b` - Background clear color (0.0-1.0)
    ///
    /// # JavaScript Example
    ///
    /// ```javascript
    /// // Draw a red rectangle on dark background
    /// app.render_rect(50, 50, 200, 100, 1.0, 0.0, 0.0, 1.0, 0.1, 0.1, 0.2);
    /// ```
    #[wasm_bindgen]
    #[allow(clippy::too_many_arguments)]
    pub fn render_rect(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
        bg_r: f64,
        bg_g: f64,
        bg_b: f64,
    ) -> Result<(), JsValue> {
        let quad = Quad::new()
            .at(x, y)
            .size(width, height)
            .color(Color::linear(r, g, b, a));

        self.render_internal(&[quad], bg_r, bg_g, bg_b)
    }

    /// Render a frame with a styled rectangle.
    ///
    /// Renders one quad with corner radius, border, and shadow support.
    /// All coordinates are in logical (CSS) pixels.
    ///
    /// # Arguments
    ///
    /// * `x`, `y` - Position in logical pixels
    /// * `width`, `height` - Size in logical pixels
    /// * `r`, `g`, `b`, `a` - Fill color (0.0-1.0)
    /// * `radius` - Corner radius in logical pixels
    /// * `border_width` - Border width in logical pixels (0 for none)
    /// * `border_r`, `border_g`, `border_b`, `border_a` - Border color
    /// * `shadow_blur` - Shadow blur radius (0 for none)
    /// * `shadow_offset_x`, `shadow_offset_y` - Shadow offset
    /// * `bg_r`, `bg_g`, `bg_b` - Background clear color
    ///
    /// # JavaScript Example
    ///
    /// ```javascript
    /// // Draw a rounded card with shadow
    /// app.render_styled_rect(
    ///     100, 100, 300, 200,     // position and size
    ///     1.0, 1.0, 1.0, 1.0,     // white fill
    ///     16,                      // corner radius
    ///     2, 0.2, 0.2, 0.2, 1.0,  // gray border
    ///     20, 4, 8,               // shadow
    ///     0.1, 0.1, 0.15          // dark background
    /// );
    /// ```
    #[wasm_bindgen]
    #[allow(clippy::too_many_arguments)]
    pub fn render_styled_rect(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
        radius: f32,
        border_width: f32,
        border_r: f32,
        border_g: f32,
        border_b: f32,
        border_a: f32,
        shadow_blur: f32,
        shadow_offset_x: f32,
        shadow_offset_y: f32,
        bg_r: f64,
        bg_g: f64,
        bg_b: f64,
    ) -> Result<(), JsValue> {
        let quad = Quad::new()
            .at(x, y)
            .size(width, height)
            .color(Color::linear(r, g, b, a))
            .corner_radius(radius)
            .border(
                border_width,
                Color::linear(border_r, border_g, border_b, border_a),
            )
            .shadow(
                shadow_blur,
                Color::linear(0.0, 0.0, 0.0, 0.5),
                [shadow_offset_x, shadow_offset_y],
            );

        self.render_internal(&[quad], bg_r, bg_g, bg_b)
    }

    /// Advance time for animated effects.
    ///
    /// Call this each frame with the elapsed time (e.g., from requestAnimationFrame).
    ///
    /// # Arguments
    ///
    /// * `delta_seconds` - Time since last frame in seconds
    #[wasm_bindgen]
    pub fn advance_time(&mut self, delta_seconds: f64) {
        self.time += delta_seconds;
    }

    /// Get the current animation time in seconds.
    #[wasm_bindgen]
    pub fn time(&self) -> f64 {
        self.time
    }

    // ========================================================================
    // Batch Rendering API
    // ========================================================================

    /// Begin a new frame for batch rendering.
    ///
    /// Clears the pending quad buffer. Call this at the start of each frame,
    /// then use `draw_rect()` and `draw_styled_rect()` to queue shapes,
    /// and finally call `end_frame()` to render everything at once.
    ///
    /// # JavaScript Example
    ///
    /// ```javascript
    /// function render() {
    ///     app.begin_frame();
    ///     app.draw_rect(10, 10, 100, 50, 1.0, 0.0, 0.0, 1.0);
    ///     app.draw_rect(120, 10, 100, 50, 0.0, 1.0, 0.0, 1.0);
    ///     app.end_frame(0.1, 0.1, 0.2);
    /// }
    /// ```
    #[wasm_bindgen]
    pub fn begin_frame(&mut self) {
        self.pending_quads.clear();
    }

    /// Queue a colored rectangle for batch rendering.
    ///
    /// The rectangle won't be drawn until `end_frame()` is called.
    /// All coordinates are in logical (CSS) pixels.
    ///
    /// # Arguments
    ///
    /// * `x` - X position in logical pixels
    /// * `y` - Y position in logical pixels
    /// * `width` - Width in logical pixels
    /// * `height` - Height in logical pixels
    /// * `r`, `g`, `b`, `a` - Color components (0.0-1.0)
    #[wasm_bindgen]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_rect(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    ) {
        let quad = Quad::new()
            .at(x, y)
            .size(width, height)
            .color(Color::linear(r, g, b, a));

        self.pending_quads.push(quad);
    }

    /// Queue a styled rectangle for batch rendering.
    ///
    /// The rectangle won't be drawn until `end_frame()` is called.
    /// All coordinates are in logical (CSS) pixels.
    ///
    /// # Arguments
    ///
    /// * `x`, `y` - Position in logical pixels
    /// * `width`, `height` - Size in logical pixels
    /// * `r`, `g`, `b`, `a` - Fill color (0.0-1.0)
    /// * `radius` - Corner radius in logical pixels
    /// * `border_width` - Border width in logical pixels (0 for none)
    /// * `border_r`, `border_g`, `border_b`, `border_a` - Border color
    /// * `shadow_blur` - Shadow blur radius (0 for none)
    /// * `shadow_offset_x`, `shadow_offset_y` - Shadow offset
    #[wasm_bindgen]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_styled_rect(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
        radius: f32,
        border_width: f32,
        border_r: f32,
        border_g: f32,
        border_b: f32,
        border_a: f32,
        shadow_blur: f32,
        shadow_offset_x: f32,
        shadow_offset_y: f32,
    ) {
        let quad = Quad::new()
            .at(x, y)
            .size(width, height)
            .color(Color::linear(r, g, b, a))
            .corner_radius(radius)
            .border(
                border_width,
                Color::linear(border_r, border_g, border_b, border_a),
            )
            .shadow(
                shadow_blur,
                Color::linear(0.0, 0.0, 0.0, 0.5),
                [shadow_offset_x, shadow_offset_y],
            );

        self.pending_quads.push(quad);
    }

    /// End frame and render all queued shapes.
    ///
    /// Renders all shapes queued with `draw_rect()` and `draw_styled_rect()`
    /// since the last `begin_frame()` call.
    ///
    /// # Arguments
    ///
    /// * `bg_r`, `bg_g`, `bg_b` - Background clear color (0.0-1.0)
    #[wasm_bindgen]
    pub fn end_frame(&mut self, bg_r: f64, bg_g: f64, bg_b: f64) -> Result<(), JsValue> {
        self.render_internal(&self.pending_quads.clone(), bg_r, bg_g, bg_b)
    }

    /// Internal render implementation.
    fn render_internal(
        &mut self,
        quads: &[Quad],
        bg_r: f64,
        bg_g: f64,
        bg_b: f64,
    ) -> Result<(), JsValue> {
        if self
            .preferences
            .as_ref()
            .is_some_and(crate::web::preferences::PreferenceWatcher::take_change)
        {
            self.compositor
                .set_preferences(crate::SystemPreferences::detect());
        }

        // Get the surface texture
        let surface_texture = self
            .context
            .get_current_texture()
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor {
                format: Some(self.context.render_format()),
                ..Default::default()
            });

        // Create command encoder
        let mut encoder =
            self.context
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Lumina Render Encoder"),
                });

        // Render using the high-level RenderRequest API
        self.compositor
            .render(
                self.context.device(),
                self.context.queue(),
                RenderRequest {
                    cursor: Some(&self.cursor),
                    ..RenderRequest::new(
                        &mut encoder,
                        &view,
                        quads,
                        wgpu::Color {
                            r: bg_r,
                            g: bg_g,
                            b: bg_b,
                            a: 1.0,
                        },
                        self.time,
                    )
                },
            )
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        let report = self.compositor.take_fidelity_report();
        crate::compositor::warn_on_start(&report, &self.last_fidelity);
        self.last_fidelity = report;

        // Submit and present
        self.context
            .queue()
            .submit(std::iter::once(encoder.finish()));
        self.context.queue().present(surface_texture);

        Ok(())
    }

    // =========================================================================
    // Text Buffer API
    // =========================================================================

    /// Create a text buffer for rendering and hit-testing.
    ///
    /// Returns a buffer ID that can be used with other text methods.
    ///
    /// # Arguments
    ///
    /// * `text` - The text content
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `max_width` - Maximum width for text wrapping (0 for no wrapping)
    ///
    /// # JavaScript Example
    ///
    /// ```javascript
    /// const bufferId = app.create_text_buffer("Hello, World!", 16, 20, 400);
    /// ```
    #[wasm_bindgen]
    #[cfg(feature = "text")]
    pub fn create_text_buffer(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
    ) -> Result<u32, JsValue> {
        let text_renderer = self
            .compositor
            .text_renderer_mut()
            .ok_or_else(|| JsValue::from_str("Text rendering not initialized"))?;

        let buffer = if max_width > 0.0 {
            text_renderer.create_buffer_with_width(text, font_size, line_height, max_width)
        } else {
            text_renderer.create_buffer(text, font_size, line_height)
        };

        let id = self.next_buffer_id;
        self.next_buffer_id += 1;
        self.text_buffers.insert(id, buffer);

        Ok(id)
    }

    /// Update the text content of an existing buffer.
    ///
    /// # Arguments
    ///
    /// * `buffer_id` - The buffer ID returned by `create_text_buffer`
    /// * `text` - The new text content
    #[wasm_bindgen]
    #[cfg(feature = "text")]
    pub fn set_text_buffer_content(&mut self, buffer_id: u32, text: &str) -> Result<(), JsValue> {
        let buffer = self
            .text_buffers
            .get_mut(&buffer_id)
            .ok_or_else(|| JsValue::from_str("Invalid buffer ID"))?;

        let text_renderer = self
            .compositor
            .text_renderer_mut()
            .ok_or_else(|| JsValue::from_str("Text rendering not initialized"))?;

        text_renderer.set_buffer_text(buffer, text);
        Ok(())
    }

    /// Delete a text buffer and free its resources.
    #[wasm_bindgen]
    #[cfg(feature = "text")]
    pub fn delete_text_buffer(&mut self, buffer_id: u32) -> bool {
        self.text_buffers.remove(&buffer_id).is_some()
    }

    /// Hit-test a point against a text buffer.
    ///
    /// Returns the character index at the given position, or -1 if outside the text.
    ///
    /// # Arguments
    ///
    /// * `buffer_id` - The buffer ID
    /// * `x`, `y` - Position relative to the text origin (in logical pixels)
    #[wasm_bindgen]
    #[cfg(feature = "text")]
    pub fn text_hit_test(&self, buffer_id: u32, x: f32, y: f32) -> i32 {
        let Some(buffer) = self.text_buffers.get(&buffer_id) else {
            return -1;
        };
        let Some(text_renderer) = self.compositor.text_renderer() else {
            return -1;
        };

        match text_renderer.hit_test(buffer, x, y) {
            Some(cursor) => cursor.index as i32,
            None => -1,
        }
    }

    /// Get cursor position for a character index.
    ///
    /// Returns [x, y, height] in logical pixels, or null if invalid.
    ///
    /// # Arguments
    ///
    /// * `buffer_id` - The buffer ID
    /// * `index` - Character index in the text
    #[wasm_bindgen]
    #[cfg(feature = "text")]
    pub fn text_cursor_position(&self, buffer_id: u32, index: u32) -> Option<Vec<f32>> {
        let buffer = self.text_buffers.get(&buffer_id)?;
        let text_renderer = self.compositor.text_renderer()?;

        let (x, y, height) = text_renderer.get_cursor_pos(buffer, index as usize)?;
        Some(vec![x, y, height])
    }

    /// Get selection rectangles for a text range.
    ///
    /// Returns an array of [x, y, width, height] rectangles (flattened).
    ///
    /// # Arguments
    ///
    /// * `buffer_id` - The buffer ID
    /// * `start` - Start character index
    /// * `end` - End character index
    #[wasm_bindgen]
    #[cfg(feature = "text")]
    pub fn text_selection_rects(&self, buffer_id: u32, start: u32, end: u32) -> Option<Vec<f32>> {
        let buffer = self.text_buffers.get(&buffer_id)?;
        let text_renderer = self.compositor.text_renderer()?;

        let rects = text_renderer.get_selection_rects(buffer, start as usize, end as usize);
        if rects.is_empty() {
            return None;
        }

        // Flatten to [x, y, w, h, x, y, w, h, ...]
        let mut result = Vec::with_capacity(rects.len() * 4);
        for (x, y, w, h) in rects {
            result.push(x);
            result.push(y);
            result.push(w);
            result.push(h);
        }
        Some(result)
    }

    /// Queue text for rendering at a position.
    ///
    /// The text will be rendered when `end_frame()` is called.
    ///
    /// # Arguments
    ///
    /// * `buffer_id` - The buffer ID
    /// * `x`, `y` - Position in logical pixels
    /// * `r`, `g`, `b`, `a` - Text color (0.0-1.0)
    #[wasm_bindgen]
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        buffer_id: u32,
        x: f32,
        y: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    ) -> Result<(), JsValue> {
        let buffer = self
            .text_buffers
            .get(&buffer_id)
            .ok_or_else(|| JsValue::from_str("Invalid buffer ID"))?;

        // Queue text using the compositor's text() builder
        let color = Color::linear(r, g, b, a);

        // Get the text content from the buffer
        let text_content: String = buffer
            .lines
            .iter()
            .map(|line| line.text())
            .collect::<Vec<_>>()
            .join("\n");

        self.compositor
            .text(&text_content)
            .at(x, y)
            .color(color)
            .queue();

        Ok(())
    }

    /// Get the measured width of a text buffer in logical pixels.
    #[wasm_bindgen]
    #[cfg(feature = "text")]
    pub fn text_buffer_width(&self, buffer_id: u32) -> f32 {
        let Some(buffer) = self.text_buffers.get(&buffer_id) else {
            return 0.0;
        };
        let Some(text_renderer) = self.compositor.text_renderer() else {
            return 0.0;
        };

        text_renderer.measure_buffer_width(buffer)
    }

    /// Get the measured height of a text buffer in logical pixels.
    #[wasm_bindgen]
    #[cfg(feature = "text")]
    pub fn text_buffer_height(&self, buffer_id: u32) -> f32 {
        let Some(buffer) = self.text_buffers.get(&buffer_id) else {
            return 0.0;
        };
        let Some(text_renderer) = self.compositor.text_renderer() else {
            return 0.0;
        };

        text_renderer.measure_buffer_height(buffer)
    }
}

// Non-wasm_bindgen methods for Rust-side access
impl LuminaApp {
    /// Get the wgpu device (for advanced Rust usage).
    pub fn device(&self) -> &wgpu::Device {
        self.context.device()
    }

    /// Get the wgpu queue (for advanced Rust usage).
    pub fn queue(&self) -> &wgpu::Queue {
        self.context.queue()
    }

    /// Get the web context (for advanced Rust usage).
    pub fn context(&self) -> &WebContext {
        &self.context
    }

    /// Get mutable access to the compositor (for advanced Rust usage).
    pub fn compositor_mut(&mut self) -> &mut Compositor {
        &mut self.compositor
    }

    /// Returns the [`FidelityReport`](crate::compositor::FidelityReport) from
    /// the most recently rendered frame, detailing any resources dropped or
    /// degraded when hitting device limits.
    pub fn last_fidelity_report(&self) -> crate::compositor::FidelityReport {
        self.last_fidelity
    }
}

impl Drop for LuminaApp {
    fn drop(&mut self) {
        // Remove the mousemove event listener to prevent memory leaks
        if let Some(closure) = self.mousemove_closure.take() {
            let _ = self
                .context
                .canvas()
                .remove_event_listener_with_callback("mousemove", closure.as_ref().unchecked_ref());
        }
    }
}

/// A reactive number signal exposed to JavaScript.
///
/// Wraps Lumina's `Signal<f64>` for use from JavaScript.
///
/// # JavaScript Example
///
/// ```javascript
/// const counter = new NumberSignal(0);
/// counter.set(42);
/// console.log(counter.get()); // 42
/// ```
#[wasm_bindgen]
pub struct NumberSignal {
    inner: Rc<RefCell<Signal<f64>>>,
}

#[wasm_bindgen]
impl NumberSignal {
    /// Create a new number signal with an initial value.
    #[wasm_bindgen(constructor)]
    pub fn new(initial: f64) -> Self {
        Self {
            inner: Rc::new(RefCell::new(Signal::new(initial))),
        }
    }

    /// Get the current value.
    #[wasm_bindgen]
    pub fn get(&self) -> f64 {
        self.inner.borrow().get()
    }

    /// Set a new value.
    #[wasm_bindgen]
    pub fn set(&self, value: f64) {
        self.inner.borrow().set(value);
    }
}

/// A reactive string signal exposed to JavaScript.
///
/// Wraps Lumina's `Signal<String>` for use from JavaScript.
#[wasm_bindgen]
pub struct StringSignal {
    inner: Rc<RefCell<Signal<String>>>,
}

#[wasm_bindgen]
impl StringSignal {
    /// Create a new string signal with an initial value.
    #[wasm_bindgen(constructor)]
    pub fn new(initial: String) -> Self {
        Self {
            inner: Rc::new(RefCell::new(Signal::new(initial))),
        }
    }

    /// Get the current value.
    #[wasm_bindgen]
    pub fn get(&self) -> String {
        self.inner.borrow().get()
    }

    /// Set a new value.
    #[wasm_bindgen]
    pub fn set(&self, value: String) {
        self.inner.borrow().set(value);
    }
}

/// A reactive boolean signal exposed to JavaScript.
///
/// Wraps Lumina's `Signal<bool>` for use from JavaScript.
#[wasm_bindgen]
pub struct BoolSignal {
    inner: Rc<RefCell<Signal<bool>>>,
}

#[wasm_bindgen]
impl BoolSignal {
    /// Create a new boolean signal with an initial value.
    #[wasm_bindgen(constructor)]
    pub fn new(initial: bool) -> Self {
        Self {
            inner: Rc::new(RefCell::new(Signal::new(initial))),
        }
    }

    /// Get the current value.
    #[wasm_bindgen]
    pub fn get(&self) -> bool {
        self.inner.borrow().get()
    }

    /// Set a new value.
    #[wasm_bindgen]
    pub fn set(&self, value: bool) {
        self.inner.borrow().set(value);
    }

    /// Toggle the value.
    #[wasm_bindgen]
    pub fn toggle(&self) {
        let current = self.inner.borrow().get();
        self.inner.borrow().set(!current);
    }
}

// =============================================================================
// View and Layout API
// =============================================================================

/// A View exposed to JavaScript for building UI hierarchies.
///
/// Views are the building blocks of Lumina's layout system. Create views,
/// style them, add children, and then create a ViewTree for layout and rendering.
///
/// # JavaScript Example
///
/// ```javascript
/// // Create a container with children
/// const container = new WebView()
///     .width(400)
///     .height(300)
///     .padding(20)
///     .background(0.2, 0.2, 0.25, 1.0)
///     .corner_radius(8);
///
/// const title = new WebView()
///     .text("Hello, Lumina!", 24, 30)
///     .text_color(1.0, 1.0, 1.0, 1.0);
///
/// container.add_child(title);
///
/// // Create a ViewTree and get layout results
/// const tree = app.create_view_tree(container, 800, 600);
/// const quads = tree.generate_quads();
/// const text = tree.generate_positioned_text();
/// ```
#[wasm_bindgen]
pub struct WebView {
    inner: View,
}

#[wasm_bindgen]
impl WebView {
    /// Create a new empty view.
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self { inner: View::new() }
    }

    /// Set the view's width in logical pixels.
    #[wasm_bindgen]
    pub fn width(mut self, value: f32) -> Self {
        self.inner = self.inner.with_style(|s| s.width(value));
        self
    }

    /// Set the view's height in logical pixels.
    #[wasm_bindgen]
    pub fn height(mut self, value: f32) -> Self {
        self.inner = self.inner.with_style(|s| s.height(value));
        self
    }

    /// Set the view's minimum width.
    #[wasm_bindgen]
    pub fn min_width(mut self, value: f32) -> Self {
        self.inner = self.inner.with_style(|s| s.min_width(value));
        self
    }

    /// Set the view's minimum height.
    #[wasm_bindgen]
    pub fn min_height(mut self, value: f32) -> Self {
        self.inner = self.inner.with_style(|s| s.min_height(value));
        self
    }

    // Note: max_width/max_height not yet available in Style API

    /// Make the view fill available width.
    #[wasm_bindgen]
    pub fn fill_width(mut self) -> Self {
        self.inner = self.inner.with_style(|s| s.width_fill());
        self
    }

    /// Make the view fill available height (using 100% fraction).
    #[wasm_bindgen]
    pub fn fill_height(mut self) -> Self {
        self.inner = self.inner.with_style(|s| s.height_fraction(1.0));
        self
    }

    /// Make the view fill both width and height.
    #[wasm_bindgen]
    pub fn fill(mut self) -> Self {
        self.inner = self.inner.with_style(|s| s.fill());
        self
    }

    /// Set padding on all sides, in logical pixels.
    #[wasm_bindgen]
    pub fn padding(mut self, value: f32) -> Self {
        self.inner = self.inner.with_style(|s| s.padding(Space::Px(value)));
        self
    }

    /// Set horizontal padding (left and right), in logical pixels.
    #[wasm_bindgen]
    pub fn padding_x(mut self, value: f32) -> Self {
        self.inner = self.inner.with_style(|s| {
            s.padding_left(Space::Px(value))
                .padding_right(Space::Px(value))
        });
        self
    }

    /// Set vertical padding (top and bottom), in logical pixels.
    #[wasm_bindgen]
    pub fn padding_y(mut self, value: f32) -> Self {
        self.inner = self.inner.with_style(|s| {
            s.padding_top(Space::Px(value))
                .padding_bottom(Space::Px(value))
        });
        self
    }

    /// Set margin on all sides.
    #[wasm_bindgen]
    pub fn margin(mut self, value: f32) -> Self {
        self.inner = self.inner.with_style(|s| s.margin(value));
        self
    }

    /// Set the gap between flex items, in logical pixels.
    #[wasm_bindgen]
    pub fn gap(mut self, value: f32) -> Self {
        self.inner = self.inner.with_style(|s| s.gap(Space::Px(value)));
        self
    }

    /// Set the background color.
    #[wasm_bindgen]
    pub fn background(mut self, r: f32, g: f32, b: f32, a: f32) -> Self {
        self.inner = self.inner.background(Color::linear(r, g, b, a));
        self
    }

    /// Set corner radius, in logical pixels.
    #[wasm_bindgen]
    pub fn corner_radius(mut self, value: f32) -> Self {
        self.inner = self
            .inner
            .with_style(|s| s.corner_radius(Radius::Px(value)));
        self
    }

    /// Set border width and color.
    #[wasm_bindgen]
    pub fn border(mut self, width: f32, r: f32, g: f32, b: f32, a: f32) -> Self {
        self.inner = self
            .inner
            .with_style(|s| s.border(width, Color::linear(r, g, b, a)));
        self
    }

    /// Add a shadow effect.
    #[wasm_bindgen]
    #[allow(clippy::too_many_arguments)]
    pub fn shadow(
        mut self,
        blur: f32,
        offset_x: f32,
        offset_y: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    ) -> Self {
        self.inner = self
            .inner
            .with_style(|s| s.shadow(blur, Color::linear(r, g, b, a), [offset_x, offset_y]));
        self
    }

    /// Set text content.
    #[wasm_bindgen]
    pub fn text(mut self, content: &str, font_size: f32, line_height: f32) -> Self {
        self.inner = self
            .inner
            .text(content)
            .font_size(font_size)
            .line_height(line_height);
        self
    }

    /// Set text color.
    #[wasm_bindgen]
    pub fn text_color(mut self, r: f32, g: f32, b: f32, a: f32) -> Self {
        self.inner = self.inner.text_color(Color::linear(r, g, b, a));
        self
    }

    /// Set layout direction to column (vertical).
    #[wasm_bindgen]
    pub fn column(mut self) -> Self {
        self.inner = self.inner.with_style(|s| s.column());
        self
    }

    /// Set layout direction to row (horizontal).
    #[wasm_bindgen]
    pub fn row(mut self) -> Self {
        self.inner = self.inner.with_style(|s| s.row());
        self
    }

    /// Center children along the main axis.
    #[wasm_bindgen]
    pub fn justify_center(mut self) -> Self {
        self.inner = self.inner.with_style(|s| s.justify(JustifyContent::Center));
        self
    }

    /// Distribute space between children.
    #[wasm_bindgen]
    pub fn justify_between(mut self) -> Self {
        self.inner = self
            .inner
            .with_style(|s| s.justify(JustifyContent::SpaceBetween));
        self
    }

    /// Center children along the cross axis.
    #[wasm_bindgen]
    pub fn align_center(mut self) -> Self {
        self.inner = self.inner.with_style(|s| s.align(AlignItems::Center));
        self
    }

    /// Stretch children along the cross axis.
    #[wasm_bindgen]
    pub fn align_stretch(mut self) -> Self {
        self.inner = self.inner.with_style(|s| s.align(AlignItems::Stretch));
        self
    }

    /// Set absolute positioning.
    #[wasm_bindgen]
    pub fn absolute(mut self) -> Self {
        self.inner = self.inner.with_style(|s| s.absolute());
        self
    }

    /// Set position for absolute views.
    #[wasm_bindgen]
    pub fn position(mut self, left: f32, top: f32) -> Self {
        self.inner = self.inner.with_style(|s| s.left(left).top(top));
        self
    }

    /// Add a child view.
    #[wasm_bindgen]
    pub fn add_child(&mut self, child: WebView) {
        self.inner = std::mem::take(&mut self.inner).child(child.inner);
    }
}

impl WebView {
    /// Take ownership of the inner View (for Rust-side use).
    /// This method is not exposed to JavaScript.
    pub fn into_view(self) -> View {
        self.inner
    }
}

impl Default for WebView {
    fn default() -> Self {
        Self::new()
    }
}

/// A ViewTree exposed to JavaScript for layout and quad generation.
///
/// Created from a WebView, this performs layout and generates
/// renderable quads and positioned text.
#[wasm_bindgen]
pub struct WebViewTree {
    tree: ViewTree,
}

#[wasm_bindgen]
impl WebViewTree {
    /// Generate quads from the laid-out view tree.
    ///
    /// Returns a flattened array of quad data:
    /// [x, y, w, h, r, g, b, a, corner_radius, ...]
    #[wasm_bindgen]
    pub fn generate_quads(&self) -> Vec<f32> {
        let quads = self.tree.generate_quads();
        crate::web_interop::flatten_quads_for_js(&quads)
    }

    /// Get the number of quads.
    #[wasm_bindgen]
    pub fn quad_count(&self) -> usize {
        self.tree.generate_quads().len()
    }

    /// Generate positioned text from the laid-out view tree.
    ///
    /// Returns a flattened array of text data:
    /// Each text item is: [x, y, font_size, line_height, r, g, b, a, content_length, ...content_bytes]
    #[wasm_bindgen]
    pub fn generate_positioned_text(&self) -> Vec<f32> {
        let text_items = self.tree.generate_positioned_text(None);
        crate::web_interop::flatten_positioned_text_for_js(&text_items)
    }

    /// Get the number of text items.
    #[wasm_bindgen]
    pub fn text_count(&self) -> usize {
        self.tree.generate_positioned_text(None).len()
    }
}

// Add ViewTree creation to LuminaApp
#[wasm_bindgen]
impl LuminaApp {
    /// Create a ViewTree from a WebView for layout and rendering.
    ///
    /// # Arguments
    ///
    /// * `root` - The root view of the UI hierarchy
    /// * `width` - Available width for layout
    /// * `height` - Available height for layout
    #[wasm_bindgen]
    pub fn create_view_tree(
        &self,
        root: WebView,
        width: f32,
        height: f32,
    ) -> Result<WebViewTree, JsValue> {
        let mut tree =
            ViewTree::new(root.into_view()).map_err(|e| JsValue::from_str(&e.to_string()))?;
        tree.compute_layout(width, height)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;
        Ok(WebViewTree { tree })
    }

    /// Render quads directly from a WebViewTree.
    ///
    /// This is a convenience method that generates quads from the view tree
    /// and adds them to the pending render queue.
    #[wasm_bindgen]
    pub fn draw_view_tree(&mut self, tree: &WebViewTree) {
        let quads = tree.tree.generate_quads();
        for quad in quads {
            self.pending_quads.push(quad);
        }
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod tests {
    use super::*;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn number_signal_get_set() {
        let signal = NumberSignal::new(42.0);
        assert_eq!(signal.get(), 42.0);

        signal.set(100.0);
        assert_eq!(signal.get(), 100.0);
    }

    #[wasm_bindgen_test]
    fn number_signal_handles_special_values() {
        let signal = NumberSignal::new(f64::INFINITY);
        assert!(signal.get().is_infinite());

        signal.set(f64::NAN);
        assert!(signal.get().is_nan());

        signal.set(f64::MIN);
        assert_eq!(signal.get(), f64::MIN);

        signal.set(f64::MAX);
        assert_eq!(signal.get(), f64::MAX);
    }

    #[wasm_bindgen_test]
    fn string_signal_get_set() {
        let signal = StringSignal::new("hello".to_string());
        assert_eq!(signal.get(), "hello");

        signal.set("world".to_string());
        assert_eq!(signal.get(), "world");
    }

    #[wasm_bindgen_test]
    fn string_signal_handles_empty() {
        let signal = StringSignal::new(String::new());
        assert_eq!(signal.get(), "");

        signal.set("non-empty".to_string());
        assert_eq!(signal.get(), "non-empty");
    }

    #[wasm_bindgen_test]
    fn bool_signal_get_set() {
        let signal = BoolSignal::new(false);
        assert!(!signal.get());

        signal.set(true);
        assert!(signal.get());
    }

    #[wasm_bindgen_test]
    fn bool_signal_toggle() {
        let signal = BoolSignal::new(false);
        assert!(!signal.get());

        signal.toggle();
        assert!(signal.get());

        signal.toggle();
        assert!(!signal.get());
    }

    #[wasm_bindgen_test]
    async fn lumina_app_creation() {
        // Setup test canvas
        let document = web_sys::window().unwrap().document().unwrap();
        let canvas = document.create_element("canvas").unwrap();
        canvas.set_id("test-app-canvas");
        document.body().unwrap().append_child(&canvas).unwrap();

        let result = LuminaApp::create("test-app-canvas").await;

        // Clean up
        canvas.remove();

        // App creation may fail in headless environments without GPU
        match result {
            Ok(app) => {
                assert!(app.fps() >= 0.0);
                assert!(app.device_pixel_ratio() >= 1.0);
            }
            Err(_) => {
                // Expected in headless testing environments
            }
        }
    }

    #[wasm_bindgen_test]
    fn now_returns_positive_timestamp() {
        let timestamp = now();
        assert!(timestamp >= 0.0, "Timestamp should be non-negative");
    }

    #[wasm_bindgen_test]
    fn now_increases_over_time() {
        let t1 = now();
        // Small busy loop to ensure some time passes
        let mut sum = 0.0f64;
        for i in 0..1000 {
            sum += (i as f64).sin();
        }
        let _ = sum; // Prevent optimization
        let t2 = now();
        assert!(t2 >= t1, "Second timestamp should be >= first");
    }

    #[wasm_bindgen_test]
    fn request_animation_frame_returns_id() {
        // Create a simple callback function
        let callback = js_sys::Function::new_no_args("void 0");
        let result = request_animation_frame(&callback);

        match result {
            Ok(id) => {
                assert!(id > 0, "Frame request ID should be positive");
                // Cancel it to clean up
                let _ = cancel_animation_frame(id);
            }
            Err(_) => {
                // May fail in some test environments
            }
        }
    }

    #[wasm_bindgen_test]
    fn cancel_animation_frame_accepts_valid_id() {
        // Create and immediately cancel a frame request
        let callback = js_sys::Function::new_no_args("void 0");
        if let Ok(id) = request_animation_frame(&callback) {
            let cancel_result = cancel_animation_frame(id);
            assert!(cancel_result.is_ok(), "Cancel should succeed with valid ID");
        }
    }

    #[wasm_bindgen_test]
    async fn lumina_app_time_tracking() {
        // Setup test canvas
        let document = web_sys::window().unwrap().document().unwrap();
        let canvas = document.create_element("canvas").unwrap();
        canvas.set_id("test-time-canvas");
        document.body().unwrap().append_child(&canvas).unwrap();

        let result = LuminaApp::create("test-time-canvas").await;

        // Clean up canvas
        canvas.remove();

        if let Ok(mut app) = result {
            // Initial time should be 0
            assert_eq!(app.time(), 0.0);

            // Advance time
            app.advance_time(0.016); // ~60fps
            assert!((app.time() - 0.016).abs() < 0.001);

            // Advance more
            app.advance_time(0.016);
            assert!((app.time() - 0.032).abs() < 0.001);
        }
    }

    #[wasm_bindgen_test]
    async fn lumina_app_dimensions() {
        // Setup test canvas with specific size
        let document = web_sys::window().unwrap().document().unwrap();
        let canvas: web_sys::HtmlCanvasElement = document
            .create_element("canvas")
            .unwrap()
            .dyn_into()
            .unwrap();
        canvas.set_id("test-dimensions-canvas");
        canvas.set_width(800);
        canvas.set_height(600);
        document.body().unwrap().append_child(&canvas).unwrap();

        let result = LuminaApp::create("test-dimensions-canvas").await;

        // Clean up canvas
        canvas.remove();

        if let Ok(app) = result {
            // Physical size should match what we set
            assert_eq!(app.width(), 800);
            assert_eq!(app.height(), 600);

            // Logical size depends on DPR
            let dpr = app.device_pixel_ratio();
            let expected_logical_w = 800.0 / dpr as f32;
            let expected_logical_h = 600.0 / dpr as f32;

            assert!((app.logical_width() - expected_logical_w).abs() < 0.1);
            assert!((app.logical_height() - expected_logical_h).abs() < 0.1);
        }
    }
}
