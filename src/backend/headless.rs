//! Headless rendering context for testing and PNG output.
//!
//! This module provides GPU rendering without a window surface,
//! primarily for golden image tests and CI pipelines.


use crate::backend::buffers::QuadInstance;
use crate::backend::pipelines::{SdfPipeline, Uniforms};
use crate::backend::readback::TextureReadback;
use crate::backend::render_targets::RenderTarget;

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
}

impl Default for HeadlessConfig {
    fn default() -> Self {
        Self {
            width: 800,
            height: 600,
            force_software: false, // Use available GPU by default
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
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
}

/// Errors that can occur during headless rendering.
#[derive(Debug)]
pub enum HeadlessError {
    /// Failed to request a GPU adapter
    AdapterRequest,
    /// Failed to request a device
    DeviceRequest(wgpu::RequestDeviceError),
    /// I/O error (e.g., saving PNG)
    Io(std::io::Error),
    /// Image encoding error
    ImageError(String),
}

impl std::fmt::Display for HeadlessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AdapterRequest => write!(f, "failed to request GPU adapter"),
            Self::DeviceRequest(e) => write!(f, "failed to request device: {}", e),
            Self::Io(e) => write!(f, "I/O error: {}", e),
            Self::ImageError(e) => write!(f, "image error: {}", e),
        }
    }
}

impl std::error::Error for HeadlessError {}

impl From<std::io::Error> for HeadlessError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<wgpu::RequestDeviceError> for HeadlessError {
    fn from(e: wgpu::RequestDeviceError) -> Self {
        Self::DeviceRequest(e)
    }
}

/// Headless rendering context for GPU rendering without a window.
///
/// Use this for testing and generating PNG screenshots.
///
/// # Example
/// ```ignore
/// let config = HeadlessConfig::new(400, 300);
/// let mut ctx = pollster::block_on(HeadlessContext::new(config))?;
///
/// let instances = vec![QuadInstance { /* ... */ }];
/// ctx.render(&instances, wgpu::Color::WHITE);
///
/// let pixels = ctx.read_pixels();
/// ctx.save_png("output.png")?;
/// ```
pub struct HeadlessContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
    render_target: RenderTarget,
    sdf_pipeline: SdfPipeline,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    width: u32,
    height: u32,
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

        // Request adapter - try software first if requested, fall back to any available
        let adapter = if config.force_software {
            // Try software adapter first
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
                    // Fall back to any available adapter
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
            // Use any available adapter
            instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                })
                .await
                .map_err(|_| HeadlessError::AdapterRequest)?
        };

        // Request device with default limits
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Headless Device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::default(),
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        // Create render target
        let render_target = RenderTarget::new(
            &device,
            config.width,
            config.height,
            config.format,
            Some("Headless Render Target"),
        );

        // Create SDF pipeline
        let sdf_pipeline = SdfPipeline::new(&device, &queue, config.format);

        // Create initial instance buffer (will grow as needed)
        let initial_capacity = 256;
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Headless Instance Buffer"),
            size: (initial_capacity * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            device,
            queue,
            render_target,
            sdf_pipeline,
            instance_buffer,
            instance_capacity: initial_capacity,
            width: config.width,
            height: config.height,
        })
    }

    /// Renders quad instances to the internal render target.
    pub fn render(&mut self, instances: &[QuadInstance], clear_color: wgpu::Color) {
        if instances.is_empty() {
            // Still need to clear the target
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
                            load: wgpu::LoadOp::Clear(clear_color),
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
            return;
        }

        // Grow instance buffer if needed
        if instances.len() > self.instance_capacity {
            let new_capacity = instances.len().next_power_of_two();
            self.instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Headless Instance Buffer"),
                size: (new_capacity * std::mem::size_of::<QuadInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_capacity = new_capacity;
        }

        // Write instances to buffer
        self.queue
            .write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(instances));

        // Update uniforms
        let uniforms = Uniforms {
            viewport_size: [self.width as f32, self.height as f32],
            time: 0.0,
            _padding: 0.0,
        };
        self.sdf_pipeline.update_uniforms(&self.queue, &uniforms);

        // Create command encoder and render pass
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Render Encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Headless Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.render_target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            pass.set_pipeline(self.sdf_pipeline.pipeline());
            pass.set_bind_group(0, self.sdf_pipeline.uniform_bind_group(), &[]);
            pass.set_bind_group(1, self.sdf_pipeline.dummy_texture_bind_group(), &[]);
            pass.set_vertex_buffer(0, self.sdf_pipeline.vertex_buffer().slice(..));
            pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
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

        readback.read_pixels_blocking(&self.device)
    }


    /// Returns a reference to the device.
    #[inline]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Returns a reference to the queue.
    #[inline]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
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
}
