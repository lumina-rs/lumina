//! Core renderer implementation.

use std::sync::Arc;

use thiserror::Error;

use crate::backend::buffers::QuadInstance;
use crate::backend::pipelines::{SdfPipeline, Uniforms};

#[cfg(feature = "text")]
use crate::api::Color;
#[cfg(feature = "text")]
use crate::backend::buffers::TextInstance;
#[cfg(feature = "text")]
use crate::backend::pipelines::{TextPipeline, TextUniforms};
#[cfg(feature = "text")]
use crate::text::{GlyphAtlas, TextRenderer};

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
    ///
    /// Use this when you know the mode is supported. For automatic fallback
    /// to supported modes, use [`select_best`](Self::select_best) instead.
    pub fn to_wgpu(self) -> wgpu::PresentMode {
        match self {
            Self::Vsync => wgpu::PresentMode::AutoVsync,
            Self::Mailbox => wgpu::PresentMode::Mailbox,
            Self::Immediate => wgpu::PresentMode::Immediate,
            Self::FifoRelaxed => wgpu::PresentMode::FifoRelaxed,
        }
    }

    /// Selects the best available mode from the surface capabilities.
    ///
    /// If the requested mode is not supported, falls back to a similar mode:
    /// - `Mailbox` → `FifoRelaxed` → `Fifo`
    /// - `Immediate` → `Mailbox` → `Fifo`
    /// - `FifoRelaxed` → `Fifo`
    /// - `Vsync` → `Fifo`
    pub fn select_best(self, capabilities: &wgpu::SurfaceCapabilities) -> wgpu::PresentMode {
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
    /// HiDPI scale factor for logical to physical coordinate conversion.
    scale_factor: f32,
    /// Text rendering pipeline (requires `text` feature).
    #[cfg(feature = "text")]
    text_pipeline: TextPipeline,
    /// Text instance buffer for batched glyph rendering.
    #[cfg(feature = "text")]
    text_instance_buffer: wgpu::Buffer,
    /// Current capacity of the text instance buffer.
    #[cfg(feature = "text")]
    text_instance_capacity: usize,
    /// Text renderer for shaping and glyph rasterization.
    #[cfg(feature = "text")]
    text_renderer: TextRenderer,
    /// Glyph atlas for texture caching.
    #[cfg(feature = "text")]
    glyph_atlas: GlyphAtlas,
    /// Queued text to render in the next frame.
    #[cfg(feature = "text")]
    queued_text: Vec<QueuedText>,
}

/// Text queued for rendering via the simple `text()` API.
#[cfg(feature = "text")]
#[derive(Clone)]
struct QueuedText {
    content: String,
    position: [f32; 2],
    font_size: f32,
    line_height: f32,
    color: Color,
    max_width: Option<f32>,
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

        // Create text pipeline and buffer (requires text feature)
        #[cfg(feature = "text")]
        let text_pipeline = TextPipeline::new(&device, &queue, surface_format);

        #[cfg(feature = "text")]
        let text_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Text Instance Buffer"),
            size: (INITIAL_INSTANCE_CAPACITY * std::mem::size_of::<TextInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create text renderer and glyph atlas (requires text feature)
        #[cfg(feature = "text")]
        let text_renderer = TextRenderer::new();

        #[cfg(feature = "text")]
        let glyph_atlas = GlyphAtlas::with_default_size(&device);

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
            scale_factor: 1.0,
            #[cfg(feature = "text")]
            text_pipeline,
            #[cfg(feature = "text")]
            text_instance_buffer,
            #[cfg(feature = "text")]
            text_instance_capacity: INITIAL_INSTANCE_CAPACITY,
            #[cfg(feature = "text")]
            text_renderer,
            #[cfg(feature = "text")]
            glyph_atlas,
            #[cfg(feature = "text")]
            queued_text: Vec::new(),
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

    /// Returns the current HiDPI scale factor.
    #[inline]
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Sets the HiDPI scale factor.
    ///
    /// All rendering coordinates are in logical pixels. The renderer
    /// automatically scales to physical pixels for crisp rendering.
    ///
    /// Call this when the window's scale factor changes. This automatically
    /// syncs the scale factor to the internal TextRenderer (if the `text`
    /// feature is enabled).
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = scale;
        #[cfg(feature = "text")]
        self.text_renderer.set_scale_factor(scale);
    }

    /// Returns a reference to the text pipeline.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    #[inline]
    pub fn text_pipeline(&self) -> &TextPipeline {
        &self.text_pipeline
    }

    /// Returns a mutable reference to the internal TextRenderer.
    ///
    /// Use this for advanced text operations like creating text buffers
    /// or preparing text instances directly.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    #[inline]
    pub fn text_renderer(&mut self) -> &mut TextRenderer {
        &mut self.text_renderer
    }

    /// Returns a mutable reference to the internal GlyphAtlas.
    ///
    /// Use this for advanced operations like checking atlas usage
    /// or clearing the cache.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    #[inline]
    pub fn glyph_atlas(&mut self) -> &mut GlyphAtlas {
        &mut self.glyph_atlas
    }

    /// Returns the glyph atlas texture view for advanced usage.
    ///
    /// This is needed when rendering text through the low-level
    /// `frame().text()` API.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    #[inline]
    pub fn glyph_atlas_view(&self) -> &wgpu::TextureView {
        self.glyph_atlas.texture_view()
    }

    /// Begins a new frame for rendering.
    ///
    /// Returns a [`Frame`] builder that collects draw commands. Call `.present()`
    /// on the frame to execute all commands and display the result.
    ///
    /// # Arguments
    /// * `clear_color` - Background color to clear with
    /// * `time` - Current time in seconds for animated effects
    ///
    /// # Errors
    /// Returns an error if the surface texture cannot be acquired.
    ///
    /// # Example
    /// ```no_run
    /// # use lumina::Renderer;
    /// # fn example(renderer: &mut Renderer, quads: &[lumina::QuadInstance]) -> Result<(), lumina::backend::RenderError> {
    /// renderer.frame(wgpu::Color::BLACK, 0.0)?
    ///     .quads(quads)
    ///     .present()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn frame(
        &mut self,
        clear_color: wgpu::Color,
        time: f32,
    ) -> Result<Frame<'_, 'window>, RenderError> {
        // Acquire surface texture upfront
        let output = self.surface.get_current_texture()?;
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [
                self.surface_config.width as f32,
                self.surface_config.height as f32,
            ],
            time,
            _padding: 0.0,
        };
        self.sdf_pipeline.update_uniforms(&self.queue, &uniforms);

        // Update text uniforms
        #[cfg(feature = "text")]
        {
            let text_uniforms = TextUniforms {
                viewport_size: [
                    self.surface_config.width as f32,
                    self.surface_config.height as f32,
                ],
                _padding: [0.0, 0.0],
            };
            self.text_pipeline.update_uniforms(&self.queue, &text_uniforms);
        }

        Ok(Frame {
            renderer: self,
            output,
            view,
            clear_color,
            quads: None,
            #[cfg(feature = "text")]
            text: None,
        })
    }

    /// Queues text for rendering in the next frame.
    ///
    /// Returns a [`TextBuilder`] for configuring the text. Call `.queue()` to
    /// add the text to the render queue, which will be automatically rendered
    /// when `frame().present()` is called.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::api::Color;
    ///
    /// renderer.text("Hello, World!")
    ///     .at(100.0, 50.0)
    ///     .size(24.0)
    ///     .color(Color::WHITE)
    ///     .queue();
    ///
    /// renderer.frame(wgpu::Color::BLACK, 0.0)?
    ///     .quads(&quads)
    ///     .present()?;  // Queued text is automatically rendered
    /// ```
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn text(&mut self, content: &str) -> TextBuilder<'_, 'window> {
        TextBuilder {
            renderer: self,
            content: content.to_string(),
            position: [0.0, 0.0],
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
            max_width: None,
        }
    }

    /// Clears all queued text.
    ///
    /// This is called automatically after `frame().present()`, but can be
    /// called manually if you want to discard queued text without rendering.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn clear_text_queue(&mut self) {
        self.queued_text.clear();
    }
}

/// Builder for configuring text to be queued for rendering.
///
/// Created by [`Renderer::text()`]. Call `.queue()` to add the text to the
/// render queue.
///
/// # Example
///
/// ```ignore
/// use lumina::api::Color;
///
/// renderer.text("Score: 100")
///     .at(10.0, 10.0)
///     .size(32.0)
///     .color(Color::from_rgb(1.0, 0.8, 0.0))
///     .queue();
/// ```
#[cfg(feature = "text")]
pub struct TextBuilder<'r, 'w> {
    renderer: &'r mut Renderer<'w>,
    content: String,
    position: [f32; 2],
    font_size: f32,
    line_height: f32,
    color: Color,
    max_width: Option<f32>,
}

#[cfg(feature = "text")]
impl<'r, 'w> TextBuilder<'r, 'w> {
    /// Sets the position for the text (top-left corner).
    ///
    /// Coordinates are in logical pixels.
    #[inline]
    pub fn at(mut self, x: f32, y: f32) -> Self {
        self.position = [x, y];
        self
    }

    /// Sets the font size in logical pixels.
    ///
    /// Default is 16.0.
    #[inline]
    pub fn size(mut self, font_size: f32) -> Self {
        self.font_size = font_size;
        // Update line height to match if not explicitly set
        self.line_height = font_size * 1.25;
        self
    }

    /// Sets the line height in logical pixels.
    ///
    /// Default is 1.25x the font size.
    #[inline]
    pub fn line_height(mut self, height: f32) -> Self {
        self.line_height = height;
        self
    }

    /// Sets the text color.
    ///
    /// Default is white.
    #[inline]
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// Sets maximum width for text wrapping.
    ///
    /// If not set, text will not wrap.
    #[inline]
    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    /// Queues this text for rendering.
    ///
    /// The text will be rendered when `frame().present()` is called.
    pub fn queue(self) {
        self.renderer.queued_text.push(QueuedText {
            content: self.content,
            position: self.position,
            font_size: self.font_size,
            line_height: self.line_height,
            color: self.color,
            max_width: self.max_width,
        });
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

/// A frame being built for rendering.
///
/// Collects draw commands via builder methods, then executes them
/// all in a single render pass when [`present()`](Self::present) is called.
///
/// # Example
/// ```no_run
/// # use lumina::Renderer;
/// # fn example(renderer: &mut Renderer, quads: &[lumina::QuadInstance]) -> Result<(), lumina::backend::RenderError> {
/// renderer.frame(wgpu::Color::BLACK, 0.0)?
///     .quads(quads)
///     .present()?;
/// # Ok(())
/// # }
/// ```
pub struct Frame<'r, 'window> {
    renderer: &'r mut Renderer<'window>,
    output: wgpu::SurfaceTexture,
    view: wgpu::TextureView,
    clear_color: wgpu::Color,
    quads: Option<&'r [QuadInstance]>,
    #[cfg(feature = "text")]
    text: Option<(&'r [TextInstance], &'r wgpu::TextureView)>,
}

impl<'r, 'window> Frame<'r, 'window> {
    /// Adds quad instances to render.
    ///
    /// Quads are rendered first (back to front), before text.
    /// Coordinates are in logical pixels; HiDPI scaling is automatic.
    #[inline]
    pub fn quads(mut self, instances: &'r [QuadInstance]) -> Self {
        self.quads = Some(instances);
        self
    }

    /// Adds text instances to render.
    ///
    /// Text is rendered on top of quads with alpha blending.
    /// Coordinates are in logical pixels; HiDPI scaling is automatic.
    ///
    /// # Arguments
    /// * `instances` - Text glyph instances from `TextRenderer::prepare_buffer()`
    /// * `atlas_view` - The glyph atlas texture view
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    #[inline]
    pub fn text(mut self, instances: &'r [TextInstance], atlas_view: &'r wgpu::TextureView) -> Self {
        self.text = Some((instances, atlas_view));
        self
    }

    /// Executes all draw commands and presents the frame.
    ///
    /// # Errors
    /// Returns an error if rendering fails.
    pub fn present(self) -> Result<(), RenderError> {
        let scale = self.renderer.scale_factor;

        // Process queued text from renderer.text() API
        #[cfg(feature = "text")]
        let queued_text_instances: Vec<TextInstance> = {
            // Take queued text and prepare instances
            let queued = std::mem::take(&mut self.renderer.queued_text);
            let mut all_instances = Vec::new();

            for text in queued {
                // Create buffer for this text
                let buffer = if let Some(width) = text.max_width {
                    self.renderer.text_renderer.create_buffer_with_width(
                        &text.content,
                        text.font_size,
                        text.line_height,
                        width,
                    )
                } else {
                    self.renderer.text_renderer.create_buffer(
                        &text.content,
                        text.font_size,
                        text.line_height,
                    )
                };

                // Prepare instances
                let instances = self.renderer.text_renderer.prepare_buffer(
                    &buffer,
                    &mut self.renderer.glyph_atlas,
                    &self.renderer.queue,
                    text.position,
                    text.color.into(),
                );
                all_instances.extend(instances);
            }

            all_instances
        };

        // Grow quad instance buffer if needed and upload data
        if let Some(quads) = self.quads {
            if quads.len() > self.renderer.instance_capacity {
                let new_capacity = quads.len().next_power_of_two();
                self.renderer.instance_buffer =
                    self.renderer
                        .device
                        .create_buffer(&wgpu::BufferDescriptor {
                            label: Some("SDF Instance Buffer"),
                            size: (new_capacity * std::mem::size_of::<QuadInstance>()) as u64,
                            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        });
                self.renderer.instance_capacity = new_capacity;
            }

            if !quads.is_empty() {
                if scale != 1.0 {
                    let scaled: Vec<_> = quads.iter().map(|q| q.scaled(scale)).collect();
                    self.renderer.queue.write_buffer(
                        &self.renderer.instance_buffer,
                        0,
                        bytemuck::cast_slice(&scaled),
                    );
                } else {
                    self.renderer.queue.write_buffer(
                        &self.renderer.instance_buffer,
                        0,
                        bytemuck::cast_slice(quads),
                    );
                }
            }
        }

        // Combine queued text with explicit text and upload to buffer
        #[cfg(feature = "text")]
        let (text_instance_count, atlas_bind_group_key) = {
            // Determine total text instances and which atlas to use
            let explicit_text = self.text.map(|(t, _)| t).unwrap_or(&[]);
            let total_count = queued_text_instances.len() + explicit_text.len();

            if total_count == 0 {
                (0, None)
            } else {
                // Grow buffer if needed
                if total_count > self.renderer.text_instance_capacity {
                    let new_capacity = total_count.next_power_of_two();
                    self.renderer.text_instance_buffer =
                        self.renderer
                            .device
                            .create_buffer(&wgpu::BufferDescriptor {
                                label: Some("Text Instance Buffer"),
                                size: (new_capacity * std::mem::size_of::<TextInstance>()) as u64,
                                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                                mapped_at_creation: false,
                            });
                    self.renderer.text_instance_capacity = new_capacity;
                }

                // Combine all text instances (queued first, then explicit)
                let combined: Vec<TextInstance> = if scale != 1.0 {
                    queued_text_instances
                        .iter()
                        .chain(explicit_text.iter())
                        .map(|t| t.scaled(scale))
                        .collect()
                } else {
                    queued_text_instances
                        .iter()
                        .chain(explicit_text.iter())
                        .copied()
                        .collect()
                };

                self.renderer.queue.write_buffer(
                    &self.renderer.text_instance_buffer,
                    0,
                    bytemuck::cast_slice(&combined),
                );

                // Determine which atlas to use:
                // - If explicit text was provided, use that atlas
                // - Otherwise use the internal glyph atlas
                let atlas_view = if let Some((_, explicit_atlas)) = self.text {
                    explicit_atlas
                } else {
                    self.renderer.glyph_atlas.texture_view()
                };

                let key = self.renderer.text_pipeline.ensure_atlas_bind_group_cached(
                    &self.renderer.device,
                    atlas_view,
                );

                (total_count, Some(key))
            }
        };

        // Create command encoder
        let mut encoder = self
            .renderer
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Frame Encoder"),
            });

        // Single render pass for all content
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Main Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            // Draw quads first
            if let Some(quads) = self.quads
                && !quads.is_empty()
            {
                render_pass.set_pipeline(self.renderer.sdf_pipeline.pipeline());
                render_pass.set_bind_group(
                    0,
                    self.renderer.sdf_pipeline.uniform_bind_group(),
                    &[],
                );
                render_pass.set_bind_group(
                    1,
                    self.renderer.sdf_pipeline.dummy_texture_bind_group(),
                    &[],
                );
                render_pass.set_bind_group(
                    2,
                    self.renderer.sdf_pipeline.late_uniform_bind_group(),
                    &[],
                );
                render_pass
                    .set_vertex_buffer(0, self.renderer.sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, self.renderer.instance_buffer.slice(..));
                render_pass.draw(0..6, 0..quads.len() as u32);
            }

            // Draw text on top (both queued and explicit)
            #[cfg(feature = "text")]
            if text_instance_count > 0 {
                if let Some(cache_key) = atlas_bind_group_key {
                    let bind_group = self.renderer.text_pipeline.get_cached_atlas_bind_group(cache_key);
                    render_pass.set_pipeline(self.renderer.text_pipeline.pipeline());
                    render_pass.set_bind_group(
                        0,
                        self.renderer.text_pipeline.uniform_bind_group(),
                        &[],
                    );
                    render_pass.set_bind_group(1, &*bind_group, &[]);
                    render_pass
                        .set_vertex_buffer(0, self.renderer.text_pipeline.vertex_buffer().slice(..));
                    render_pass.set_vertex_buffer(1, self.renderer.text_instance_buffer.slice(..));
                    render_pass.draw(0..6, 0..text_instance_count as u32);
                }
            }
        }

        // Submit and present
        self.renderer
            .queue
            .submit(std::iter::once(encoder.finish()));
        self.output.present();

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_mode_to_wgpu() {
        assert_eq!(
            PresentationMode::Vsync.to_wgpu(),
            wgpu::PresentMode::AutoVsync
        );
        assert_eq!(
            PresentationMode::Mailbox.to_wgpu(),
            wgpu::PresentMode::Mailbox
        );
        assert_eq!(
            PresentationMode::Immediate.to_wgpu(),
            wgpu::PresentMode::Immediate
        );
        assert_eq!(
            PresentationMode::FifoRelaxed.to_wgpu(),
            wgpu::PresentMode::FifoRelaxed
        );
    }

    #[test]
    fn presentation_mode_default_is_vsync() {
        assert_eq!(PresentationMode::default(), PresentationMode::Vsync);
    }
}
