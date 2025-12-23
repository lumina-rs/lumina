//! Headless rendering context for testing and PNG output.
//!
//! This module provides GPU rendering without a window surface,
//! primarily for golden image tests and CI pipelines.
//!
//! # Example
//!
//! ```ignore
//! use lumina::{HeadlessConfig, HeadlessContext, Quad, Color};
//!
//! let config = HeadlessConfig::new(400, 300);
//! let mut ctx = pollster::block_on(HeadlessContext::new(config))?;
//!
//! // Create quads using the compositor (materials are auto-registered)
//! let instances = vec![
//!     Quad::new()
//!         .at(50.0, 50.0)
//!         .size(100.0, 100.0)
//!         .color(Color::RED)
//!         .shadow(8.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
//!         .to_instance(ctx.compositor_mut()),
//! ];
//!
//! ctx.render(&instances, wgpu::Color::WHITE);
//! ctx.save_png("output.png")?;
//! ```

use crate::backend::buffers::QuadInstance;
use crate::backend::readback::TextureReadback;
use crate::backend::render_targets::RenderTarget;
use crate::compositor::{Compositor, CompositorBuilder};

/// Configuration for headless rendering.
#[derive(Debug, Clone)]
pub struct HeadlessConfig {
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
    /// Use software/fallback adapter (for CI without GPU)
    pub force_software: bool,
    /// Texture format (default: Rgba8UnormSrgb)
    pub format: wgpu::TextureFormat,
    /// Enable high-level text API
    pub with_text: bool,
}

impl Default for HeadlessConfig {
    fn default() -> Self {
        Self {
            width: 800,
            height: 600,
            force_software: false,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            with_text: false,
        }
    }
}

impl HeadlessConfig {
    /// Creates a new configuration with the given dimensions.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            ..Default::default()
        }
    }

    /// Sets whether to force the software adapter.
    pub fn force_software(mut self, force: bool) -> Self {
        self.force_software = force;
        self
    }

    /// Sets the texture format.
    pub fn format(mut self, format: wgpu::TextureFormat) -> Self {
        self.format = format;
        self
    }

    /// Enables the high-level text API.
    ///
    /// When enabled, you can use `ctx.compositor_mut().text("Hello").at(x, y).queue()`
    /// and text will be rendered automatically.
    ///
    /// Requires the `text` feature.
    pub fn with_text(mut self) -> Self {
        self.with_text = true;
        self
    }
}

/// Errors that can occur during headless rendering.
#[derive(Debug, thiserror::Error)]
pub enum HeadlessError {
    /// Failed to request a GPU adapter
    #[error("failed to request GPU adapter")]
    AdapterRequest,
    /// Failed to request a device
    #[error("failed to request device: {0}")]
    DeviceRequest(#[from] wgpu::RequestDeviceError),
    /// I/O error (e.g., saving PNG)
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Image encoding error
    #[error("image error: {0}")]
    ImageError(String),
    /// Compositor error
    #[error("compositor error: {0}")]
    Compositor(#[from] crate::compositor::CompositorError),
}


/// Headless rendering context for GPU rendering without a window.
///
/// Uses [`Compositor`] internally for all rendering, ensuring consistent
/// behavior between headless tests and windowed applications.
///
/// # Example
///
/// ```ignore
/// let config = HeadlessConfig::new(400, 300);
/// let mut ctx = pollster::block_on(HeadlessContext::new(config))?;
///
/// // Use compositor_mut() for Quad::to_instance()
/// let quad = Quad::new()
///     .at(100.0, 75.0)
///     .size(200.0, 150.0)
///     .color(Color::RED)
///     .shadow(8.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
///     .to_instance(ctx.compositor_mut());
///
/// ctx.render(&[quad], wgpu::Color::WHITE);
/// let pixels = ctx.read_pixels();
/// ```
pub struct HeadlessContext {
    device: std::sync::Arc<wgpu::Device>,
    queue: std::sync::Arc<wgpu::Queue>,
    compositor: Compositor,
    render_target: RenderTarget,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
}

impl HeadlessContext {
    /// Creates a new headless rendering context.
    ///
    /// This is an async operation because wgpu device creation is async.
    /// Use `pollster::block_on` in tests.
    pub async fn new(config: HeadlessConfig) -> Result<Self, HeadlessError> {
        // Create instance - use all backends to maximize compatibility
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });

        // Request adapter
        let adapter = if config.force_software {
            match instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: true,
                })
                .await
            {
                Ok(adapter) => adapter,
                Err(_) => {
                    instance
                        .request_adapter(&wgpu::RequestAdapterOptions {
                            power_preference: wgpu::PowerPreference::LowPower,
                            compatible_surface: None,
                            force_fallback_adapter: false,
                        })
                        .await
                        .map_err(|_| HeadlessError::AdapterRequest)?
                }
            }
        } else {
            instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                })
                .await
                .map_err(|_| HeadlessError::AdapterRequest)?
        };

        // Request device with push constants support
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Headless Device"),
                required_features: wgpu::Features::PUSH_CONSTANTS,
                required_limits: wgpu::Limits {
                    max_push_constant_size: 128,
                    ..wgpu::Limits::default()
                },
                memory_hints: wgpu::MemoryHints::default(),
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        // Wrap in Arc for shared ownership (compositor needs them for text rendering)
        let device = std::sync::Arc::new(device);
        let queue = std::sync::Arc::new(queue);

        // Create render target for readback
        let render_target = RenderTarget::new(
            &device,
            config.width,
            config.height,
            config.format,
            Some("Headless Render Target"),
        );

        // Create compositor - this handles all rendering
        let mut builder = CompositorBuilder::new()
            .size(config.width, config.height);

        if config.with_text {
            builder = builder.with_text();
        }

        let compositor = builder.build(device.clone(), queue.clone(), config.format)?;

        Ok(Self {
            device,
            queue,
            compositor,
            render_target,
            width: config.width,
            height: config.height,
            format: config.format,
        })
    }

    /// Returns a mutable reference to the compositor.
    ///
    /// Use this for `Quad::to_instance()` which needs compositor access
    /// for material registration.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let quad = Quad::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .shadow(8.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
    ///     .to_instance(ctx.compositor_mut());
    /// ```
    #[inline]
    pub fn compositor_mut(&mut self) -> &mut Compositor {
        &mut self.compositor
    }

    /// Returns a reference to the compositor.
    #[inline]
    pub fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    /// Renders quad instances to the internal render target.
    ///
    /// Materials are handled automatically - just use `Quad::to_instance(ctx.compositor_mut())`
    /// when creating instances.
    pub fn render(&mut self, instances: &[QuadInstance], clear_color: wgpu::Color) {
        self.render_at_time(instances, clear_color, 0.0);
    }

    /// Renders quad instances with a specific time value for animations.
    pub fn render_at_time(&mut self, instances: &[QuadInstance], clear_color: wgpu::Color, time: f32) {
        use crate::Color;

        let clear = Some(Color::new(
            clear_color.r as f32,
            clear_color.g as f32,
            clear_color.b as f32,
            clear_color.a as f32,
        ));

        // Use compositor's render_to_view which handles everything
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Headless Render Encoder"),
        });

        if let Err(e) = self.compositor.render_to_view(
            &mut encoder,
            &self.render_target.view,
            instances,
            clear,
            time,
        ) {
            log::error!("Headless render failed: {}", e);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Reads back pixels from the render target as RGBA bytes.
    ///
    /// Returns a Vec with `width * height * 4` bytes (RGBA).
    pub fn read_pixels(&self) -> Vec<u8> {
        let readback = TextureReadback::new(&self.device, self.width, self.height);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Readback Encoder"),
            });

        readback.copy_texture_to_buffer(&mut encoder, &self.render_target.texture);
        self.queue.submit(std::iter::once(encoder.finish()));

        readback
            .read_pixels_blocking(&self.device)
            .expect("Failed to read pixels from GPU")
    }

    /// Saves the current render target to a PNG file.
    pub fn save_png(&self, path: &str) -> Result<(), HeadlessError> {
        let pixels = self.read_pixels();
        image::save_buffer(path, &pixels, self.width, self.height, image::ColorType::Rgba8)
            .map_err(|e| HeadlessError::ImageError(e.to_string()))
    }

    /// Returns a reference to the device.
    #[inline]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Returns the device as an Arc for sharing.
    #[inline]
    pub fn device_arc(&self) -> std::sync::Arc<wgpu::Device> {
        self.device.clone()
    }

    /// Returns a reference to the queue.
    #[inline]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Returns the queue as an Arc for sharing.
    #[inline]
    pub fn queue_arc(&self) -> std::sync::Arc<wgpu::Queue> {
        self.queue.clone()
    }

    /// Returns the render target dimensions.
    #[inline]
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns a reference to the render target.
    #[inline]
    pub fn render_target(&self) -> &RenderTarget {
        &self.render_target
    }

    /// Returns the texture format.
    #[inline]
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Returns the texture bind group layout for creating texture bind groups.
    ///
    /// Use this when loading textures via [`TextureManager`](crate::TextureManager).
    #[inline]
    pub fn texture_bind_group_layout(&self) -> Option<&wgpu::BindGroupLayout> {
        self.compositor.texture_bind_group_layout()
    }

    /// Clears the render target to a solid color.
    pub fn clear(&mut self, color: wgpu::Color) {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Clear Encoder"),
            });

        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Headless Clear Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.render_target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }
}
