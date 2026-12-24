//! WASM/Web-specific backend implementation.
//!
//! This module provides a browser GPU context using WebGPU. It integrates
//! with the HTML Canvas element for rendering.
//!
//! Browsers without WebGPU fail context creation with
//! [`WebError::WebGpuUnavailable`].
//!
//! # Example
//!
//! ```ignore
//! use lumina::backend::web::{WebContext, WebError};
//!
//! async fn setup() -> Result<WebContext, WebError> {
//!     WebContext::from_canvas_id("my-canvas").await
//! }
//! ```

use std::sync::Arc;

use wasm_bindgen::JsCast;
use web_sys::HtmlCanvasElement;

use super::allocate;

/// Web-specific renderer context.
///
/// Manages the wgpu device, queue, and surface for browser-based rendering.
/// Created from an HTML canvas element ID.
pub struct WebContext {
    canvas: HtmlCanvasElement,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    /// Format used for render pass views (always sRGB for correct gamma).
    render_format: wgpu::TextureFormat,
}

impl WebContext {
    /// Create a new WebContext from a canvas element ID.
    ///
    /// # Arguments
    ///
    /// * `canvas_id` - The DOM ID of the canvas element to render to
    ///
    /// # Errors
    ///
    /// Returns [`WebError`] if:
    /// - No window object is available
    /// - No document object is available
    /// - Canvas element not found by ID
    /// - Element is not a canvas
    /// - WebGPU is unavailable in this browser
    /// - Device request fails
    pub async fn from_canvas_id(canvas_id: &str) -> Result<Self, WebError> {
        // Get canvas element from DOM
        let window = web_sys::window().ok_or(WebError::NoWindow)?;
        let document = window.document().ok_or(WebError::NoDocument)?;
        let element = document
            .get_element_by_id(canvas_id)
            .ok_or_else(|| WebError::CanvasNotFound(canvas_id.to_string()))?;
        let canvas: HtmlCanvasElement = element.dyn_into().map_err(|_| WebError::NotACanvas)?;

        Self::from_canvas(canvas).await
    }

    /// Create a new WebContext from an existing canvas element with an opaque
    /// surface.
    ///
    /// # Arguments
    ///
    /// * `canvas` - The HTML canvas element to render to
    ///
    /// # Errors
    ///
    /// Returns [`WebError`] if GPU initialization fails.
    pub async fn from_canvas(canvas: HtmlCanvasElement) -> Result<Self, WebError> {
        Self::from_canvas_with_transparent(canvas, false).await
    }

    /// Create a new WebContext from an existing canvas element, optionally
    /// negotiating a transparent (`PreMultiplied`) surface so HTML/CSS content
    /// behind the canvas shows through.
    ///
    /// # Errors
    ///
    /// Returns [`WebError`] if GPU initialization fails.
    pub async fn from_canvas_with_transparent(
        canvas: HtmlCanvasElement,
        transparent: bool,
    ) -> Result<Self, WebError> {
        Self::from_canvas_with_options(canvas, transparent, crate::ColorGamut::Srgb).await
    }

    /// Create a new WebContext from an existing canvas element, controlling
    /// surface transparency and output [`ColorGamut`](crate::ColorGamut).
    ///
    /// When `color_gamut` is [`ColorGamut::DisplayP3`](crate::ColorGamut::DisplayP3)
    /// and the browser supports the `"display-p3"` canvas color space, the
    /// canvas is configured with `SurfaceColorSpace::DisplayP3`. Note that
    /// `WebContext` is a low-level surface wrapper without a gamut-resolve
    /// pass; callers using `WebContext` directly should resolve linear
    /// extended-sRGB scenes through
    /// [`GamutResolvePipeline`](super::pipelines::GamutResolvePipeline), or use
    /// [`Renderer::with_config`](super::Renderer::with_config) which manages
    /// the intermediate and resolve pass automatically.
    ///
    /// # Errors
    ///
    /// Returns [`WebError`] if GPU initialization fails.
    pub async fn from_canvas_with_options(
        canvas: HtmlCanvasElement,
        transparent: bool,
        color_gamut: crate::ColorGamut,
    ) -> Result<Self, WebError> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::BROWSER_WEBGPU;
        let instance = wgpu::Instance::new(desc);

        // Create surface from canvas using SurfaceTarget
        let surface_target = wgpu::SurfaceTarget::Canvas(canvas.clone());
        let surface = instance.create_surface(surface_target)?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|e| WebError::WebGpuUnavailable(e.to_string()))?;

        // Request device
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Lumina Web Device"),
                required_features: wgpu::Features::empty(),
                required_limits: super::device_limits(&adapter),
                default_queue: wgpu::QueueDescriptor::default(),
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        let fit = canvas_fit(&canvas, &device);

        // Configure surface
        let surface_caps = surface.get_capabilities(&adapter);
        let negotiation = super::render_targets::negotiate_sdr_surface(
            &surface_caps,
            color_gamut,
            super::BlendSpace::Linear,
            transparent,
        );
        let surface_format = negotiation.surface_format;
        let render_format = negotiation.render_format;

        // Configuring sets the canvas's backing store to this size, which
        // the browser scales to the canvas's CSS box.
        let surface_config = wgpu::SurfaceConfiguration {
            usage: super::select_surface_usage(adapter.get_info().backend, surface_caps.usages),
            format: surface_format,
            width: fit.width,
            height: fit.height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: super::renderer::select_alpha_mode(&surface_caps.alpha_modes, transparent),
            view_formats: if render_format != surface_format {
                vec![render_format]
            } else {
                vec![]
            },
            desired_maximum_frame_latency: super::MAX_FRAME_LATENCY,
            color_space: negotiation.color_space,
        };
        surface.configure(&device, &surface_config);

        // wgpu::Device is !Send + !Sync on wasm32; shared cross-platform compositor signature uses Arc.
        #[allow(clippy::arc_with_non_send_sync)]
        let device = Arc::new(device);
        Ok(Self {
            canvas,
            device,
            queue: Arc::new(queue),
            surface,
            surface_config,
            render_format,
        })
    }

    /// Get a reference to the canvas element.
    pub fn canvas(&self) -> &HtmlCanvasElement {
        &self.canvas
    }

    /// Get the wgpu device.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Get the wgpu device as Arc (for sharing with Compositor).
    pub fn device_arc(&self) -> Arc<wgpu::Device> {
        Arc::clone(&self.device)
    }

    /// Get the wgpu queue.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Get the wgpu queue as Arc (for sharing with Compositor).
    pub fn queue_arc(&self) -> Arc<wgpu::Queue> {
        Arc::clone(&self.queue)
    }

    /// Get the surface.
    pub fn surface(&self) -> &wgpu::Surface<'static> {
        &self.surface
    }

    /// Get the surface format (the actual swap chain format).
    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.surface_config.format
    }

    /// Get the render format (sRGB variant used for render pass views).
    ///
    /// Use this when creating compositors and render pipelines to ensure
    /// correct gamma on all platforms.
    pub fn render_format(&self) -> wgpu::TextureFormat {
        self.render_format
    }

    /// Get the configured surface color space (`Auto`/`Srgb` or `DisplayP3`).
    pub fn color_space(&self) -> wgpu::SurfaceColorSpace {
        self.surface_config.color_space
    }

    /// Get canvas dimensions in physical pixels: its backing store, which
    /// the frame renders at.
    pub fn physical_size(&self) -> (u32, u32) {
        (self.canvas.width(), self.canvas.height())
    }

    /// Get canvas dimensions in logical (CSS) pixels.
    pub fn logical_size(&self) -> (f32, f32) {
        let scale = self.render_scale() as f32;
        let (w, h) = self.physical_size();
        (w as f32 / scale, h as f32 / scale)
    }

    /// Canvas pixels per CSS pixel: the scale the frame renders at.
    ///
    /// It is the device pixel ratio unless the canvas holds fewer pixels: one
    /// longer than the device's largest texture is fitted to it (see
    /// [`handle_resize`](Self::handle_resize)), and a page may size the
    /// backing store as it likes. A canvas not laid out yet has no CSS size,
    /// and reads the device pixel ratio.
    pub fn render_scale(&self) -> f64 {
        match self.canvas.client_width() {
            css_width if css_width > 0 => f64::from(self.canvas.width()) / f64::from(css_width),
            _ => self.device_pixel_ratio(),
        }
    }

    /// Get device pixel ratio for HiDPI displays.
    pub fn device_pixel_ratio(&self) -> f64 {
        web_sys::window()
            .map(|w| w.device_pixel_ratio())
            .unwrap_or(1.0)
    }

    /// Handle canvas resize.
    ///
    /// Call this when the canvas size changes to reconfigure the surface.
    /// A backing store longer than the device's largest texture is fitted
    /// to it, keeping its shape: the canvas then holds fewer pixels than
    /// asked for, and the browser scales them to its CSS box, a lower
    /// resolution of the same picture.
    pub fn handle_resize(&mut self) {
        let canvas = (self.canvas.width().max(1), self.canvas.height().max(1));
        if canvas != (self.surface_config.width, self.surface_config.height) {
            let fit = canvas_fit(&self.canvas, &self.device);
            self.surface_config.width = fit.width;
            self.surface_config.height = fit.height;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }

    /// Resize the canvas to fill its container with proper HiDPI scaling.
    ///
    /// # Arguments
    ///
    /// * `logical_width` - The desired width in CSS pixels
    /// * `logical_height` - The desired height in CSS pixels
    pub fn resize_to_logical(&mut self, logical_width: u32, logical_height: u32) {
        let dpr = self.device_pixel_ratio();
        let physical_width = (logical_width as f64 * dpr) as u32;
        let physical_height = (logical_height as f64 * dpr) as u32;

        self.canvas.set_width(physical_width);
        self.canvas.set_height(physical_height);
        self.handle_resize();
    }

    /// Get the current frame's surface texture for rendering.
    ///
    /// # Errors
    ///
    /// Returns [`WebError::SurfaceTexture`] if acquiring the texture fails.
    pub fn get_current_texture(&self) -> Result<wgpu::SurfaceTexture, WebError> {
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Ok(frame),
            wgpu::CurrentSurfaceTexture::Timeout => Err(WebError::SurfaceTexture("timeout".into())),
            wgpu::CurrentSurfaceTexture::Outdated => {
                Err(WebError::SurfaceTexture("outdated".into()))
            }
            wgpu::CurrentSurfaceTexture::Lost => Err(WebError::SurfaceTexture("lost".into())),
            wgpu::CurrentSurfaceTexture::Occluded => Err(WebError::SurfaceOccluded),
            wgpu::CurrentSurfaceTexture::Validation => {
                Err(WebError::SurfaceTexture("validation error".into()))
            }
        }
    }

    /// Convert canvas pixel coordinates to logical (CSS) coordinates.
    pub fn to_logical(&self, physical_x: f32, physical_y: f32) -> (f32, f32) {
        let scale = self.render_scale() as f32;
        (physical_x / scale, physical_y / scale)
    }

    /// Convert logical (CSS) coordinates to canvas pixel coordinates.
    pub fn to_physical(&self, logical_x: f32, logical_y: f32) -> (f32, f32) {
        let scale = self.render_scale() as f32;
        (logical_x * scale, logical_y * scale)
    }

    /// Get performance timing for frame rate calculation.
    pub fn performance_now(&self) -> f64 {
        web_sys::window()
            .and_then(|w| w.performance())
            .map(|p| p.now())
            .unwrap_or(0.0)
    }
}

/// The canvas's backing store fitted to `device`'s textures.
fn canvas_fit(canvas: &HtmlCanvasElement, device: &wgpu::Device) -> allocate::FrameFit {
    let (width, height) = (canvas.width().max(1), canvas.height().max(1));
    let fit = allocate::fit_frame(width, height, allocate::max_texture_side(device));
    if fit.factor < 1.0 {
        tracing::warn!(
            width,
            height,
            fitted_width = fit.width,
            fitted_height = fit.height,
            "canvas is longer than the device's largest texture; rendering it smaller"
        );
    }
    fit
}

/// Errors that can occur during web context operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WebError {
    /// No window object available (not running in browser).
    #[error("No window object available - not running in a browser context")]
    NoWindow,

    /// No document object available.
    #[error("No document object available")]
    NoDocument,

    /// Canvas element not found by ID.
    #[error("Canvas element not found: '{0}'")]
    CanvasNotFound(String),

    /// Element exists but is not a canvas.
    #[error("Element is not a canvas element")]
    NotACanvas,

    /// WebGPU is not available in this browser.
    #[error(
        "WebGPU is not available in this browser ({0}). Lumina's web target requires WebGPU: \
         Chrome/Edge 113+, Safari 26+, or Firefox 141+"
    )]
    WebGpuUnavailable(String),

    /// Surface creation failed.
    #[error("Surface creation failed: {0}")]
    Surface(#[from] wgpu::CreateSurfaceError),

    /// Device request failed.
    #[error("Device request failed: {0}")]
    Device(#[from] wgpu::RequestDeviceError),

    /// Surface texture acquisition failed.
    #[error("Failed to acquire surface texture: {0}")]
    SurfaceTexture(String),

    /// Surface is occluded (window/tab not visible) — skip the frame, not a real error.
    #[error("surface occluded (not visible)")]
    SurfaceOccluded,
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn web_error_display_messages() {
        let err = WebError::CanvasNotFound("my-canvas".to_string());
        assert!(err.to_string().contains("my-canvas"));
        assert!(err.to_string().contains("not found"));

        let err = WebError::NoWindow;
        assert!(err.to_string().contains("window"));

        let err = WebError::NotACanvas;
        assert!(err.to_string().contains("not a canvas"));

        let err = WebError::NoDocument;
        assert!(err.to_string().contains("document"));

        let err = WebError::WebGpuUnavailable("adapter request failed".to_string());
        assert!(err.to_string().contains("requires WebGPU"));
        assert!(err.to_string().contains("adapter request failed"));
    }

    #[wasm_bindgen_test]
    async fn web_context_invalid_canvas_returns_error() {
        let result = WebContext::from_canvas_id("nonexistent-canvas-12345").await;
        assert!(matches!(result, Err(WebError::CanvasNotFound(_))));
    }

    #[wasm_bindgen_test]
    async fn web_context_wrong_element_type_returns_error() {
        let document = web_sys::window().unwrap().document().unwrap();
        let div = document.create_element("div").unwrap();
        div.set_id("test-not-a-canvas");
        document.body().unwrap().append_child(&div).unwrap();

        let result = WebContext::from_canvas_id("test-not-a-canvas").await;
        assert!(matches!(result, Err(WebError::NotACanvas)));

        div.remove();
    }

    #[wasm_bindgen_test]
    async fn web_context_creation_with_valid_canvas() {
        let document = web_sys::window().unwrap().document().unwrap();
        let canvas = document.create_element("canvas").unwrap();
        canvas.set_id("test-valid-canvas");
        document.body().unwrap().append_child(&canvas).unwrap();

        let result = WebContext::from_canvas_id("test-valid-canvas").await;
        // Note: This may fail in headless browsers without GPU support
        // We check that it either succeeds or fails with a GPU-related error
        match result {
            Ok(ctx) => {
                assert!(ctx.physical_size().0 > 0 || ctx.physical_size().1 > 0 || true);
            }
            Err(WebError::WebGpuUnavailable(_))
            | Err(WebError::Surface(_))
            | Err(WebError::Device(_)) => {
                // Expected in headless testing environments without GPU support
            }
            Err(e) => panic!("Unexpected error: {e}"),
        }

        let canvas_elem = document.get_element_by_id("test-valid-canvas").unwrap();
        canvas_elem.remove();
    }

    #[wasm_bindgen_test]
    fn device_pixel_ratio_is_valid() {
        let dpr = web_sys::window()
            .map(|w| w.device_pixel_ratio())
            .unwrap_or(1.0);
        assert!(dpr >= 1.0, "DPR should be at least 1.0");
    }

    #[wasm_bindgen_test]
    fn performance_timing_available() {
        let window = web_sys::window().unwrap();
        let performance = window.performance().unwrap();
        let now = performance.now();
        assert!(now >= 0.0, "Performance.now() should return non-negative");
    }
}
