//! Core renderer implementation.

use std::sync::Arc;

use thiserror::Error;

use crate::backend::buffers::QuadInstance;
use crate::backend::pipelines::{SdfPipeline, Uniforms};

/// Errors that can occur during rendering.
#[derive(Debug, Error)]
pub enum RenderError {
    /// Failed to request GPU adapter
    #[error("failed to request GPU adapter")]
    AdapterRequest,
    /// Failed to request GPU device
    #[error("failed to request GPU device: {0}")]
    DeviceRequest(#[from] wgpu::RequestDeviceError),
    /// Surface error
    #[error("surface error: {0}")]
    Surface(#[from] wgpu::SurfaceError),
    /// Failed to create surface
    #[error("failed to create surface: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
}

/// Presentation mode for frame display.
///
/// Different modes trade off between latency, tearing, and frame pacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentationMode {
    /// VSync enabled - frames wait for display refresh (no tearing, higher latency).
    #[default]
    Vsync,
    /// Mailbox - uncapped framerate, old frames are discarded (lowest latency, no tearing).
    /// Ideal for 120fps+ high-refresh displays.
    Mailbox,
    /// Immediate - uncapped framerate with possible tearing (lowest latency).
    Immediate,
    /// FIFO Relaxed - adaptive VSync that may tear if frames miss their deadline.
    FifoRelaxed,
}

impl PresentationMode {
    /// Converts to the corresponding wgpu PresentMode.
    fn to_wgpu(self) -> wgpu::PresentMode {
        match self {
            Self::Vsync => wgpu::PresentMode::AutoVsync,
            Self::Mailbox => wgpu::PresentMode::Mailbox,
            Self::Immediate => wgpu::PresentMode::Immediate,
            Self::FifoRelaxed => wgpu::PresentMode::FifoRelaxed,
        }
    }

    /// Selects the best available mode from the surface capabilities.
    fn select_best(self, capabilities: &wgpu::SurfaceCapabilities) -> wgpu::PresentMode {
        let desired = self.to_wgpu();

        // Check if desired mode is available
        if capabilities.present_modes.contains(&desired) {
            return desired;
        }

        // Fallback chain based on preference
        match self {
            Self::Mailbox => {
                // Mailbox -> FifoRelaxed -> Fifo
                if capabilities.present_modes.contains(&wgpu::PresentMode::FifoRelaxed) {
                    wgpu::PresentMode::FifoRelaxed
                } else {
                    wgpu::PresentMode::Fifo
                }
            }
            Self::Immediate => {
                // Immediate -> Mailbox -> Fifo
                if capabilities.present_modes.contains(&wgpu::PresentMode::Mailbox) {
                    wgpu::PresentMode::Mailbox
                } else {
                    wgpu::PresentMode::Fifo
                }
            }
            Self::FifoRelaxed => {
                // FifoRelaxed -> Fifo
                wgpu::PresentMode::Fifo
            }
            Self::Vsync => wgpu::PresentMode::Fifo,
        }
    }
}

/// The main renderer that manages GPU state and rendering.
pub struct Renderer<'window> {
    #[allow(dead_code)]
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'window>,
    surface_config: wgpu::SurfaceConfiguration,
    surface_caps: wgpu::SurfaceCapabilities,
    sdf_pipeline: SdfPipeline,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    presentation_mode: PresentationMode,
}

/// Maximum number of quad instances that can be rendered in a single draw call.
const INITIAL_INSTANCE_CAPACITY: usize = 1024;

impl<'window> Renderer<'window> {
    /// Creates a new renderer attached to a window.
    ///
    /// # Errors
    /// Returns an error if GPU initialization fails.
    pub async fn new(
        window: impl Into<wgpu::SurfaceTarget<'window>>,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        Self::with_presentation_mode(window, width, height, PresentationMode::default()).await
    }

    /// Creates a new renderer with a specific presentation mode.
    ///
    /// Use `PresentationMode::Mailbox` for high-refresh displays (120fps+)
    /// to achieve the lowest latency without tearing.
    ///
    /// # Errors
    /// Returns an error if GPU initialization fails.
    pub async fn with_presentation_mode(
        window: impl Into<wgpu::SurfaceTarget<'window>>,
        width: u32,
        height: u32,
        presentation_mode: PresentationMode,
    ) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });

        let surface = instance.create_surface(window)?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .map_err(|_| RenderError::AdapterRequest)?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Lumina Device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        // Configure the surface
        let surface_caps = surface.get_capabilities(&adapter);
        let surface_format = surface_caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(surface_caps.formats[0]);

        // Select the best available present mode
        let actual_present_mode = presentation_mode.select_best(&surface_caps);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode: actual_present_mode,
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        // Create the SDF pipeline
        let sdf_pipeline = SdfPipeline::new(&device, &queue, surface_format);

        // Initialize uniforms with viewport size
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time: 0.0,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(&queue, &uniforms);

        // Create instance buffer
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("SDF Instance Buffer"),
            size: (INITIAL_INSTANCE_CAPACITY * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            surface,
            surface_config,
            surface_caps,
            sdf_pipeline,
            instance_buffer,
            instance_capacity: INITIAL_INSTANCE_CAPACITY,
            presentation_mode,
        })
    }

    /// Resizes the rendering surface.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }

    /// Returns the current surface dimensions.
    #[inline]
    pub fn size(&self) -> (u32, u32) {
        (self.surface_config.width, self.surface_config.height)
    }

    /// Returns a reference to the GPU device.
    #[inline]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Returns a reference to the command queue.
    #[inline]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Returns the current surface configuration.
    #[inline]
    pub fn surface_config(&self) -> &wgpu::SurfaceConfiguration {
        &self.surface_config
    }

    /// Returns a reference to the SDF pipeline.
    #[inline]
    pub fn sdf_pipeline(&self) -> &SdfPipeline {
        &self.sdf_pipeline
    }

    /// Returns the current presentation mode.
    #[inline]
    pub fn presentation_mode(&self) -> PresentationMode {
        self.presentation_mode
    }

    /// Returns the actual wgpu present mode being used.
    ///
    /// This may differ from the requested mode if it wasn't available.
    #[inline]
    pub fn actual_present_mode(&self) -> wgpu::PresentMode {
        self.surface_config.present_mode
    }

    /// Sets the presentation mode.
    ///
    /// Use `PresentationMode::Mailbox` for high-refresh displays to achieve
    /// the lowest latency without tearing. Falls back to the best available
    /// mode if the requested mode isn't supported.
    pub fn set_presentation_mode(&mut self, mode: PresentationMode) {
        self.presentation_mode = mode;
        self.surface_config.present_mode = mode.select_best(&self.surface_caps);
        self.surface.configure(&self.device, &self.surface_config);
    }

    /// Returns the available presentation modes for this surface.
    pub fn available_present_modes(&self) -> &[wgpu::PresentMode] {
        &self.surface_caps.present_modes
    }

    /// Returns true if the specified presentation mode is available.
    pub fn is_present_mode_available(&self, mode: PresentationMode) -> bool {
        self.surface_caps
            .present_modes
            .contains(&mode.to_wgpu())
    }

    /// Returns a reference to the GPU adapter.
    #[inline]
    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    /// Renders a frame with the given quad instances.
    ///
    /// # Arguments
    /// * `instances` - The quad instances to render
    /// * `clear_color` - The background color to clear with
    /// * `time` - Current time in seconds for animated effects
    ///
    /// # Errors
    /// Returns an error if the surface texture cannot be acquired.
    pub fn render(
        &mut self,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
    ) -> Result<(), RenderError> {
        // Update uniforms
        let uniforms = Uniforms {
            viewport_size: [
                self.surface_config.width as f32,
                self.surface_config.height as f32,
            ],
            time,
            _padding: 0.0,
        };
        self.sdf_pipeline.update_uniforms(&self.queue, &uniforms);

        // Grow instance buffer if needed
        if instances.len() > self.instance_capacity {
            let new_capacity = instances.len().next_power_of_two();
            self.instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("SDF Instance Buffer"),
                size: (new_capacity * std::mem::size_of::<QuadInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_capacity = new_capacity;
        }

        // Upload instance data
        if !instances.is_empty() {
            self.queue
                .write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(instances));
        }

        // Get the surface texture
        let output = self.surface.get_current_texture()?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        // Create command encoder
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        // Render pass
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("SDF Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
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

            if !instances.is_empty() {
                render_pass.set_pipeline(self.sdf_pipeline.pipeline());
                render_pass.set_bind_group(0, self.sdf_pipeline.uniform_bind_group(), &[]);
                render_pass.set_bind_group(1, self.sdf_pipeline.dummy_texture_bind_group(), &[]);
                render_pass.set_vertex_buffer(0, self.sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
                render_pass.draw(0..6, 0..instances.len() as u32);
            }
        }

        // Submit commands and present
        self.queue.submit(std::iter::once(encoder.finish()));
        output.present();

        Ok(())
    }
}

/// Creates a renderer from an Arc<Window> (convenience for common use case).
impl Renderer<'static> {
    /// Creates a new renderer from an Arc<Window>.
    ///
    /// This is a convenience method for the common case of using winit with Arc<Window>.
    ///
    /// # Errors
    /// Returns an error if GPU initialization fails.
    pub async fn from_arc_window(
        window: Arc<winit::window::Window>,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        Self::new(window, width, height).await
    }
}
