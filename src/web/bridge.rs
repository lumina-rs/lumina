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

use wasm_bindgen::prelude::*;

use crate::api::Signal;
use crate::backend::buffers::QuadInstance;
use crate::backend::pipelines::SdfPipeline;
use crate::backend::web::WebContext;
use crate::compositor::Compositor;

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
    sdf_pipeline: SdfPipeline,
    instance_buffer: wgpu::Buffer,
    signals: HashMap<String, SignalHandle>,
    last_frame_time: f64,
    frame_count: u32,
    fps: f64,
    time: f32,
    /// Pending quads for batch rendering
    pending_quads: Vec<QuadInstance>,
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

        // Create SDF pipeline for rendering shapes
        let sdf_pipeline = SdfPipeline::new(
            context.device(),
            context.queue(),
            context.surface_format(),
        );

        // Create instance buffer for quad instances (start with capacity for 1000 quads)
        let instance_buffer = context.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lumina Instance Buffer"),
            size: (std::mem::size_of::<QuadInstance>() * 1000) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create and initialize compositor with pre-warmed pipelines
        let (width, height) = context.physical_size();
        let scale_factor = context.device_pixel_ratio() as f32;
        let compositor = Compositor::new(
            context.device(),
            context.queue(),
            width,
            height,
            context.surface_format(),
            scale_factor,
        )
        .map_err(|e| wasm_bindgen::JsValue::from_str(&e.to_string()))?;

        Ok(Self {
            context,
            compositor,
            sdf_pipeline,
            instance_buffer,
            signals: HashMap::new(),
            last_frame_time: 0.0,
            frame_count: 0,
            fps: 60.0,
            time: 0.0,
            pending_quads: Vec::with_capacity(1000),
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
    /// Call this when the canvas size changes (e.g., on window resize).
    #[wasm_bindgen]
    pub fn handle_resize(&mut self) {
        self.context.handle_resize();

        // Resize compositor
        let (width, height) = self.context.physical_size();
        self.compositor.resize(self.context.device(), width, height);

        // Update scale factor in case it changed
        self.compositor
            .set_scale_factor(self.context.device_pixel_ratio() as f32);
    }

    /// Resize the canvas to fill its container.
    ///
    /// # Arguments
    ///
    /// * `logical_width` - Width in CSS pixels
    /// * `logical_height` - Height in CSS pixels
    #[wasm_bindgen]
    pub fn resize_to_logical(&mut self, logical_width: u32, logical_height: u32) {
        self.context.resize_to_logical(logical_width, logical_height);
        self.handle_resize();
    }

    /// Get the current frames per second.
    #[wasm_bindgen]
    pub fn fps(&self) -> f64 {
        self.fps
    }

    /// Get the device pixel ratio.
    #[wasm_bindgen]
    pub fn device_pixel_ratio(&self) -> f64 {
        self.context.device_pixel_ratio()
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
        self.frame_count += 1;

        let elapsed = now - self.last_frame_time;
        if elapsed >= 1000.0 {
            self.fps = (self.frame_count as f64) / (elapsed / 1000.0);
            self.frame_count = 0;
            self.last_frame_time = now;
        }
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
        let quad = QuadInstance::new()
            .at(x, y)
            .size(width, height)
            .color(r, g, b, a);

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
        let quad = QuadInstance::new()
            .at(x, y)
            .size(width, height)
            .color(r, g, b, a)
            .corner_radius(radius)
            .border(border_width, border_r, border_g, border_b, border_a)
            .shadow(
                shadow_blur,
                [0.0, 0.0, 0.0, 0.5],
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
    pub fn advance_time(&mut self, delta_seconds: f32) {
        self.time += delta_seconds;
    }

    /// Get the current animation time in seconds.
    #[wasm_bindgen]
    pub fn time(&self) -> f32 {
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
        let quad = QuadInstance::new()
            .at(x, y)
            .size(width, height)
            .color(r, g, b, a);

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
        let quad = QuadInstance::new()
            .at(x, y)
            .size(width, height)
            .color(r, g, b, a)
            .corner_radius(radius)
            .border(border_width, border_r, border_g, border_b, border_a)
            .shadow(
                shadow_blur,
                [0.0, 0.0, 0.0, 0.5],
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
        quads: &[QuadInstance],
        bg_r: f64,
        bg_g: f64,
        bg_b: f64,
    ) -> Result<(), JsValue> {
        // Get the surface texture
        let surface_texture = self
            .context
            .get_current_texture()
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        // Create command encoder
        let mut encoder = self
            .context
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Lumina Render Encoder"),
            });

        // Render using compositor
        let clear_color = wgpu::Color {
            r: bg_r,
            g: bg_g,
            b: bg_b,
            a: 1.0,
        };

        self.compositor
            .render(
                &mut encoder,
                self.context.queue(),
                &view,
                &self.sdf_pipeline,
                &self.instance_buffer,
                quads,
                clear_color,
                self.time,
                None,
            )
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        // Submit and present
        self.context.queue().submit(std::iter::once(encoder.finish()));
        surface_texture.present();

        Ok(())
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
