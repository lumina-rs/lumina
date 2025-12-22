//! Headless rendering context for testing and PNG output.
//!
//! This module provides GPU rendering without a window surface,
//! primarily for golden image tests and CI pipelines.
//!
//! # Text Rendering
//!
//! The headless context supports all text rendering modes:
//! - **Raster text**: `render_text()` for basic text rendering
//! - **Styled text**: `render_styled_text()` for outlines and shadows
//! - **SDF text**: `render_sdf_text()` for resolution-independent text (feature: `text-sdf`)
//!
//! For a higher-level API that manages atlases and text preparation, see
//! [`HeadlessTextRenderer`].

use crate::backend::buffers::{QuadInstance, StyledTextInstance, TextInstance};
use crate::backend::materials::MaterialBuffer;
use crate::backend::pipelines::{SdfPipeline, SdfPushConstants, StyledTextPipeline, TextPipeline, TextUniforms};
use crate::backend::readback::TextureReadback;
use crate::backend::render_targets::RenderTarget;

#[cfg(feature = "text-sdf")]
use crate::backend::buffers::SdfTextInstance;
#[cfg(feature = "text-sdf")]
use crate::backend::pipelines::{SdfTextPipeline, SdfTextUniforms};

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
    format: wgpu::TextureFormat,

    // Text rendering support
    text_pipeline: TextPipeline,
    styled_text_pipeline: StyledTextPipeline,
    text_instance_buffer: wgpu::Buffer,
    text_instance_capacity: usize,

    // SDF text rendering (feature-gated)
    #[cfg(feature = "text-sdf")]
    sdf_text_pipeline: SdfTextPipeline,
    #[cfg(feature = "text-sdf")]
    sdf_text_instance_buffer: wgpu::Buffer,
    #[cfg(feature = "text-sdf")]
    sdf_text_instance_capacity: usize,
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
                required_features: wgpu::Features::PUSH_CONSTANTS,
                required_limits: wgpu::Limits { max_push_constant_size: 128, ..wgpu::Limits::default() },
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

        // Create text pipelines
        let text_pipeline = TextPipeline::new(&device, &queue, config.format);
        let styled_text_pipeline = StyledTextPipeline::new(&device, &queue, config.format);

        // Create text instance buffer (uses larger of TextInstance and StyledTextInstance)
        let text_initial_capacity = 256;
        let text_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Headless Text Instance Buffer"),
            size: (text_initial_capacity * std::mem::size_of::<StyledTextInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Create SDF text pipeline and buffer (feature-gated)
        #[cfg(feature = "text-sdf")]
        let sdf_text_pipeline = SdfTextPipeline::new(&device, &queue, config.format);

        #[cfg(feature = "text-sdf")]
        let sdf_text_instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Headless SDF Text Instance Buffer"),
            size: (text_initial_capacity * std::mem::size_of::<SdfTextInstance>()) as u64,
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
            format: config.format,
            text_pipeline,
            styled_text_pipeline,
            text_instance_buffer,
            text_instance_capacity: text_initial_capacity,
            #[cfg(feature = "text-sdf")]
            sdf_text_pipeline,
            #[cfg(feature = "text-sdf")]
            sdf_text_instance_buffer,
            #[cfg(feature = "text-sdf")]
            sdf_text_instance_capacity: text_initial_capacity,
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

        // Prepare push constants
        let push_constants = SdfPushConstants::without_cursor(
            [self.width as f32, self.height as f32],
            0.0,
        );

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
            pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
            pass.set_bind_group(0, self.sdf_pipeline.dummy_texture_bind_group(), &[]);
            pass.set_bind_group(1, self.sdf_pipeline.default_materials_gradients_bind_group(), &[]);
            pass.set_vertex_buffer(0, self.sdf_pipeline.vertex_buffer().slice(..));
            pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Renders quad instances with a custom materials buffer for effects.
    ///
    /// Use this when quads have `material_id` set to reference materials
    /// in the provided buffer. Materials enable shadows, borders, and gradients.
    ///
    /// # Example
    /// ```ignore
    /// use lumina::{Material, MaterialBuffer, QuadInstance, Color};
    ///
    /// // Create materials
    /// let mut materials = MaterialBuffer::new(ctx.device(), 8);
    /// let shadow_id = materials.add(Material::new().shadow(8.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0]));
    /// materials.upload(ctx.queue());
    ///
    /// // Create quad using that material
    /// let quad = QuadInstance::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .color(Color::WHITE)
    ///     .material_id(shadow_id);
    ///
    /// ctx.render_with_materials(&[quad], &materials, wgpu::Color::WHITE);
    /// ```
    pub fn render_with_materials(
        &mut self,
        instances: &[QuadInstance],
        materials: &MaterialBuffer,
        clear_color: wgpu::Color,
    ) {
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

        // Prepare push constants
        let push_constants = SdfPushConstants::without_cursor(
            [self.width as f32, self.height as f32],
            0.0,
        );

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

            // Create combined bind group with custom materials and default gradients/polygons
            let combined_bind_group = self.sdf_pipeline.create_materials_bind_group_with_defaults(
                &self.device,
                materials.gpu_buffer(),
            );

            pass.set_pipeline(self.sdf_pipeline.pipeline());
            pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
            pass.set_bind_group(0, self.sdf_pipeline.dummy_texture_bind_group(), &[]);
            pass.set_bind_group(1, &combined_bind_group, &[]);
            pass.set_vertex_buffer(0, self.sdf_pipeline.vertex_buffer().slice(..));
            pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Renders quad instances with custom materials and gradients buffers.
    ///
    /// Use this when quads have `material_id` set to reference materials with
    /// `gradient_id` fields that reference gradients in the provided buffer.
    ///
    /// # Example
    /// ```ignore
    /// use lumina::{Gradient, GradientBuffer, Material, MaterialBuffer, QuadInstance, Color};
    ///
    /// // Create gradients
    /// let mut gradients = GradientBuffer::new(ctx.device())?;
    /// let sunset = Gradient::linear(45.0)
    ///     .stop(Color::from_rgb(1.0, 0.4, 0.4), 0.0)
    ///     .stop(Color::from_rgb(0.4, 0.4, 1.0), 1.0)
    ///     .build();
    /// let grad_id = gradients.add(sunset);
    /// gradients.sync(ctx.device(), ctx.queue())?;
    ///
    /// // Create material using that gradient
    /// let mut materials = MaterialBuffer::new(ctx.device(), 8)?;
    /// let mat_id = materials.add(Material::new().advanced_gradient(grad_id).build());
    /// materials.upload(ctx.queue());
    ///
    /// // Create quad using that material
    /// let quad = QuadInstance::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .material_id(mat_id);
    ///
    /// ctx.render_with_materials_and_gradients(&[quad], &materials, &gradients, wgpu::Color::WHITE);
    /// ```
    pub fn render_with_materials_and_gradients(
        &mut self,
        instances: &[QuadInstance],
        materials: &crate::backend::materials::MaterialBuffer,
        gradients: &crate::backend::gradients::GradientBuffer,
        clear_color: wgpu::Color,
    ) {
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

        // Prepare push constants
        let push_constants = SdfPushConstants::without_cursor(
            [self.width as f32, self.height as f32],
            0.0,
        );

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

            // Create combined bind group with custom materials and gradients (uses default polygons)
            let combined_bind_group = self.sdf_pipeline.create_materials_gradients_bind_group_with_default_polygons(
                &self.device,
                materials.gpu_buffer(),
                gradients.gpu_buffer(),
            );

            pass.set_pipeline(self.sdf_pipeline.pipeline());
            pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
            pass.set_bind_group(0, self.sdf_pipeline.dummy_texture_bind_group(), &[]);
            pass.set_bind_group(1, &combined_bind_group, &[]);
            pass.set_vertex_buffer(0, self.sdf_pipeline.vertex_buffer().slice(..));
            pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Renders quad instances with custom materials, gradients, and time for animations.
    ///
    /// Use this for testing animated effects like displacement.
    pub fn render_with_materials_and_gradients_at_time(
        &mut self,
        instances: &[QuadInstance],
        materials: &crate::backend::materials::MaterialBuffer,
        gradients: &crate::backend::gradients::GradientBuffer,
        clear_color: wgpu::Color,
        time: f32,
    ) {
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

        // Prepare push constants with specified time
        let push_constants = SdfPushConstants::without_cursor(
            [self.width as f32, self.height as f32],
            time,
        );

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

            // Create combined bind group with custom materials and gradients (uses default polygons)
            let combined_bind_group = self.sdf_pipeline.create_materials_gradients_bind_group_with_default_polygons(
                &self.device,
                materials.gpu_buffer(),
                gradients.gpu_buffer(),
            );

            pass.set_pipeline(self.sdf_pipeline.pipeline());
            pass.set_push_constants(wgpu::ShaderStages::VERTEX_FRAGMENT, 0, push_constants.as_bytes());
            pass.set_bind_group(0, self.sdf_pipeline.dummy_texture_bind_group(), &[]);
            pass.set_bind_group(1, &combined_bind_group, &[]);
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

        readback.read_pixels_blocking(&self.device).expect("Failed to read pixels from GPU")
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

    /// Returns the texture bind group layout for creating texture bind groups.
    ///
    /// Use this with [`TextureManager`](crate::TextureManager) to load textures.
    #[inline]
    pub fn texture_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        self.sdf_pipeline.texture_bind_group_layout()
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

    // =========================================================================
    // Text Rendering
    // =========================================================================

    /// Renders text instances to the render target.
    ///
    /// # Arguments
    /// * `instances` - Text instances to render
    /// * `atlas_bind_group` - Bind group for the glyph atlas texture
    /// * `clear_color` - Background color (use `None` to preserve existing content)
    ///
    /// # Example
    /// ```ignore
    /// let atlas_bind_group = ctx.create_text_atlas_bind_group(atlas.texture_view());
    /// ctx.render_text(&instances, &atlas_bind_group, Some(wgpu::Color::WHITE));
    /// ```
    pub fn render_text(
        &mut self,
        instances: &[TextInstance],
        atlas_bind_group: &wgpu::BindGroup,
        clear_color: Option<wgpu::Color>,
    ) {
        if instances.is_empty() {
            if let Some(color) = clear_color {
                self.clear(color);
            }
            return;
        }

        // Grow instance buffer if needed
        if instances.len() > self.text_instance_capacity {
            let new_capacity = instances.len().next_power_of_two();
            self.text_instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Headless Text Instance Buffer"),
                size: (new_capacity * std::mem::size_of::<TextInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.text_instance_capacity = new_capacity;
        }

        // Write instances to buffer
        self.queue.write_buffer(
            &self.text_instance_buffer,
            0,
            bytemuck::cast_slice(instances),
        );

        // Update uniforms
        let uniforms = TextUniforms {
            viewport_size: [self.width as f32, self.height as f32],
            _padding: [0.0, 0.0],
        };
        self.text_pipeline.update_uniforms(&self.queue, &uniforms);

        // Create command encoder and render pass
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Text Render Encoder"),
            });

        {
            let load_op = match clear_color {
                Some(color) => wgpu::LoadOp::Clear(color),
                None => wgpu::LoadOp::Load,
            };

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Headless Text Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.render_target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: load_op,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            pass.set_pipeline(self.text_pipeline.pipeline());
            pass.set_bind_group(0, self.text_pipeline.uniform_bind_group(), &[]);
            pass.set_bind_group(1, atlas_bind_group, &[]);
            pass.set_vertex_buffer(0, self.text_pipeline.vertex_buffer().slice(..));
            pass.set_vertex_buffer(1, self.text_instance_buffer.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Renders styled text instances with outlines and shadows.
    ///
    /// # Arguments
    /// * `instances` - Styled text instances to render
    /// * `atlas_bind_group` - Bind group for the glyph atlas texture
    /// * `clear_color` - Background color (use `None` to preserve existing content)
    pub fn render_styled_text(
        &mut self,
        instances: &[StyledTextInstance],
        atlas_bind_group: &wgpu::BindGroup,
        clear_color: Option<wgpu::Color>,
    ) {
        if instances.is_empty() {
            if let Some(color) = clear_color {
                self.clear(color);
            }
            return;
        }

        // Grow instance buffer if needed
        if instances.len() > self.text_instance_capacity {
            let new_capacity = instances.len().next_power_of_two();
            self.text_instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Headless Text Instance Buffer"),
                size: (new_capacity * std::mem::size_of::<StyledTextInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.text_instance_capacity = new_capacity;
        }

        // Write instances to buffer
        self.queue.write_buffer(
            &self.text_instance_buffer,
            0,
            bytemuck::cast_slice(instances),
        );

        // Update uniforms
        let uniforms = TextUniforms {
            viewport_size: [self.width as f32, self.height as f32],
            _padding: [0.0, 0.0],
        };
        self.styled_text_pipeline
            .update_uniforms(&self.queue, &uniforms);

        // Create command encoder and render pass
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Styled Text Render Encoder"),
            });

        {
            let load_op = match clear_color {
                Some(color) => wgpu::LoadOp::Clear(color),
                None => wgpu::LoadOp::Load,
            };

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Headless Styled Text Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.render_target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: load_op,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            pass.set_pipeline(self.styled_text_pipeline.pipeline());
            pass.set_bind_group(0, self.styled_text_pipeline.uniform_bind_group(), &[]);
            pass.set_bind_group(1, atlas_bind_group, &[]);
            pass.set_vertex_buffer(0, self.styled_text_pipeline.vertex_buffer().slice(..));
            pass.set_vertex_buffer(1, self.text_instance_buffer.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Creates a bind group for a glyph atlas texture (raster text).
    ///
    /// Use this when you have a [`GlyphAtlas`](crate::text::GlyphAtlas) and need
    /// to create a bind group for rendering.
    pub fn create_text_atlas_bind_group(&self, atlas_view: &wgpu::TextureView) -> wgpu::BindGroup {
        self.text_pipeline
            .create_atlas_bind_group(&self.device, atlas_view)
    }

    /// Creates a bind group for a styled text atlas texture.
    pub fn create_styled_text_atlas_bind_group(
        &self,
        atlas_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.styled_text_pipeline
            .create_atlas_bind_group(&self.device, atlas_view)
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

// =============================================================================
// SDF Text Rendering (feature: text-sdf)
// =============================================================================

#[cfg(feature = "text-sdf")]
impl HeadlessContext {
    /// Renders SDF text instances.
    ///
    /// SDF text is resolution-independent and remains sharp at any scale.
    ///
    /// # Arguments
    /// * `instances` - SDF text instances to render
    /// * `atlas_bind_group` - Bind group for the SDF atlas texture
    /// * `atlas_size` - Size of the atlas texture in pixels
    /// * `sdf_range` - SDF range used during generation
    /// * `clear_color` - Background color (use `None` to preserve existing content)
    pub fn render_sdf_text(
        &mut self,
        instances: &[SdfTextInstance],
        atlas_bind_group: &wgpu::BindGroup,
        atlas_size: u32,
        sdf_range: f32,
        clear_color: Option<wgpu::Color>,
    ) {
        if instances.is_empty() {
            if let Some(color) = clear_color {
                self.clear(color);
            }
            return;
        }

        // Grow instance buffer if needed
        if instances.len() > self.sdf_text_instance_capacity {
            let new_capacity = instances.len().next_power_of_two();
            self.sdf_text_instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Headless SDF Text Instance Buffer"),
                size: (new_capacity * std::mem::size_of::<SdfTextInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.sdf_text_instance_capacity = new_capacity;
        }

        // Write instances to buffer
        self.queue.write_buffer(
            &self.sdf_text_instance_buffer,
            0,
            bytemuck::cast_slice(instances),
        );

        // Update uniforms
        let uniforms = SdfTextUniforms::new(
            [self.width as f32, self.height as f32],
            [atlas_size as f32, atlas_size as f32],
            sdf_range,
        );
        self.sdf_text_pipeline
            .update_uniforms(&self.queue, &uniforms);

        // Create command encoder and render pass
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless SDF Text Render Encoder"),
            });

        {
            let load_op = match clear_color {
                Some(color) => wgpu::LoadOp::Clear(color),
                None => wgpu::LoadOp::Load,
            };

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Headless SDF Text Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.render_target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: load_op,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            pass.set_pipeline(self.sdf_text_pipeline.pipeline());
            pass.set_bind_group(0, self.sdf_text_pipeline.uniform_bind_group(), &[]);
            pass.set_bind_group(1, atlas_bind_group, &[]);
            pass.set_vertex_buffer(0, self.sdf_text_pipeline.vertex_buffer().slice(..));
            pass.set_vertex_buffer(1, self.sdf_text_instance_buffer.slice(..));
            pass.draw(0..6, 0..instances.len() as u32);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Creates a bind group for an SDF atlas texture.
    ///
    /// Use this when you have an [`SdfAtlas`](crate::text::SdfAtlas) and need
    /// to create a bind group for rendering.
    pub fn create_sdf_atlas_bind_group(&self, atlas_view: &wgpu::TextureView) -> wgpu::BindGroup {
        self.sdf_text_pipeline
            .create_atlas_bind_group(&self.device, atlas_view)
    }
}

// =============================================================================
// HeadlessTextRenderer - High-level convenience API (requires `text` feature)
// =============================================================================

#[cfg(feature = "text")]
use crate::text::{GlyphAtlas, TextRenderer};

#[cfg(feature = "text")]
/// High-level helper for headless text rendering.
///
/// This struct wraps [`HeadlessContext`] and manages the glyph atlas and text
/// renderer automatically, providing a simple API for rendering text to PNG.
///
/// # Example
///
/// ```ignore
/// let mut renderer = HeadlessTextRenderer::new(800, 400).await?;
///
/// // Render raster text
/// renderer.render_text("Hello, World!", 24.0, [50.0, 100.0], [1.0, 1.0, 1.0, 1.0]);
/// renderer.save_png("hello.png")?;
///
/// // Clear and render styled text
/// renderer.clear([0.1, 0.1, 0.1, 1.0]);
/// renderer.render_styled_text(
///     "Styled!",
///     24.0,
///     [50.0, 100.0],
///     TextStyle::new()
///         .fill([1.0, 1.0, 1.0, 1.0])
///         .outline([0.0, 0.0, 0.0, 1.0], 2.0),
/// );
/// renderer.save_png("styled.png")?;
/// ```
pub struct HeadlessTextRenderer {
    ctx: HeadlessContext,
    text_renderer: TextRenderer,
    glyph_atlas: GlyphAtlas,
    atlas_bind_group: wgpu::BindGroup,
    styled_atlas_bind_group: wgpu::BindGroup,
    #[cfg(feature = "text-sdf")]
    sdf_atlas: crate::text::SdfAtlas,
    #[cfg(feature = "text-sdf")]
    sdf_generator: crate::text::SdfGenerator,
    #[cfg(feature = "text-sdf")]
    sdf_atlas_bind_group: wgpu::BindGroup,
}

#[cfg(feature = "text")]
impl HeadlessTextRenderer {
    /// Creates a new headless text renderer with the given dimensions.
    ///
    /// This is an async operation because GPU device creation is async.
    /// Use `pollster::block_on` in tests and examples.
    pub async fn new(width: u32, height: u32) -> Result<Self, HeadlessError> {
        Self::with_config(HeadlessConfig::new(width, height)).await
    }

    /// Creates a new headless text renderer with custom configuration.
    pub async fn with_config(config: HeadlessConfig) -> Result<Self, HeadlessError> {
        let ctx = HeadlessContext::new(config).await?;

        // Create text rendering resources
        let text_renderer = TextRenderer::new();
        let glyph_atlas = GlyphAtlas::with_default_size(ctx.device());

        // Create bind groups
        let atlas_bind_group = ctx.create_text_atlas_bind_group(glyph_atlas.texture_view());
        let styled_atlas_bind_group =
            ctx.create_styled_text_atlas_bind_group(glyph_atlas.texture_view());

        // Create SDF resources (feature-gated)
        #[cfg(feature = "text-sdf")]
        let sdf_atlas = crate::text::SdfAtlas::with_default_size(ctx.device());
        #[cfg(feature = "text-sdf")]
        let sdf_generator = crate::text::SdfGenerator::new();
        #[cfg(feature = "text-sdf")]
        let sdf_atlas_bind_group = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

        Ok(Self {
            ctx,
            text_renderer,
            glyph_atlas,
            atlas_bind_group,
            styled_atlas_bind_group,
            #[cfg(feature = "text-sdf")]
            sdf_atlas,
            #[cfg(feature = "text-sdf")]
            sdf_generator,
            #[cfg(feature = "text-sdf")]
            sdf_atlas_bind_group,
        })
    }

    /// Renders raster text to the render target.
    ///
    /// # Arguments
    /// * `text` - The text to render
    /// * `font_size` - Font size in pixels
    /// * `position` - Position [x, y] in pixels
    /// * `color` - Text color [r, g, b, a]
    ///
    /// # Note
    /// This method does NOT clear the render target. Call [`clear`](Self::clear)
    /// first if you want a clean background.
    pub fn render_text(
        &mut self,
        text: &str,
        font_size: f32,
        position: [f32; 2],
        color: [f32; 4],
    ) {
        let line_height = font_size * 1.2;
        let buffer = self.text_renderer.create_buffer(text, font_size, line_height);
        let instances = self.text_renderer.prepare_buffer(
            &buffer,
            &mut self.glyph_atlas,
            self.ctx.queue(),
            position,
            color,
        );

        self.ctx
            .render_text(&instances, &self.atlas_bind_group, None);
    }

    /// Renders raster text and clears the background.
    ///
    /// Convenience method that clears and renders in one call.
    pub fn render_text_with_clear(
        &mut self,
        text: &str,
        font_size: f32,
        position: [f32; 2],
        color: [f32; 4],
        clear_color: [f32; 4],
    ) {
        let clear = wgpu::Color {
            r: clear_color[0] as f64,
            g: clear_color[1] as f64,
            b: clear_color[2] as f64,
            a: clear_color[3] as f64,
        };

        let line_height = font_size * 1.2;
        let buffer = self.text_renderer.create_buffer(text, font_size, line_height);
        let instances = self.text_renderer.prepare_buffer(
            &buffer,
            &mut self.glyph_atlas,
            self.ctx.queue(),
            position,
            color,
        );

        self.ctx
            .render_text(&instances, &self.atlas_bind_group, Some(clear));
    }

    /// Renders styled text with outlines and shadows.
    ///
    /// # Arguments
    /// * `text` - The text to render
    /// * `font_size` - Font size in pixels
    /// * `position` - Position [x, y] in pixels
    /// * `style` - Text styling options
    pub fn render_styled_text(
        &mut self,
        text: &str,
        font_size: f32,
        position: [f32; 2],
        style: crate::text::TextStyle,
    ) {
        let line_height = font_size * 1.2;
        let buffer = self.text_renderer.create_buffer(text, font_size, line_height);
        let instances = self.text_renderer.prepare_buffer_styled(
            &buffer,
            &mut self.glyph_atlas,
            self.ctx.queue(),
            position,
            style,
        );

        self.ctx
            .render_styled_text(&instances, &self.styled_atlas_bind_group, None);
    }

    /// Clears the render target to a solid color.
    pub fn clear(&mut self, color: [f32; 4]) {
        let wgpu_color = wgpu::Color {
            r: color[0] as f64,
            g: color[1] as f64,
            b: color[2] as f64,
            a: color[3] as f64,
        };
        self.ctx.clear(wgpu_color);
    }

    /// Reads back pixels from the render target.
    ///
    /// Returns RGBA bytes (width * height * 4 bytes).
    pub fn read_pixels(&self) -> Vec<u8> {
        self.ctx.read_pixels()
    }

    /// Returns the dimensions of the render target.
    pub fn dimensions(&self) -> (u32, u32) {
        self.ctx.dimensions()
    }

    /// Saves the current render target to a PNG file.
    pub fn save_png(&self, path: &str) -> Result<(), HeadlessError> {
        let pixels = self.ctx.read_pixels();
        let (width, height) = self.ctx.dimensions();
        image::save_buffer(path, &pixels, width, height, image::ColorType::Rgba8)
            .map_err(|e| HeadlessError::ImageError(e.to_string()))
    }

    /// Returns a reference to the underlying HeadlessContext.
    pub fn context(&self) -> &HeadlessContext {
        &self.ctx
    }

    /// Returns a mutable reference to the underlying HeadlessContext.
    pub fn context_mut(&mut self) -> &mut HeadlessContext {
        &mut self.ctx
    }

    /// Returns a mutable reference to the text renderer.
    pub fn text_renderer_mut(&mut self) -> &mut TextRenderer {
        &mut self.text_renderer
    }

    /// Returns a mutable reference to the glyph atlas.
    pub fn glyph_atlas_mut(&mut self) -> &mut GlyphAtlas {
        &mut self.glyph_atlas
    }
}

// SDF text methods for HeadlessTextRenderer
#[cfg(feature = "text-sdf")]
impl HeadlessTextRenderer {
    /// Renders SDF text to the render target.
    ///
    /// SDF text remains sharp at any scale, making it ideal for headlines,
    /// animated text, and zoom features.
    ///
    /// # Arguments
    /// * `text` - The text to render
    /// * `font_size` - Base font size (for layout calculation)
    /// * `target_size` - Actual display size in pixels
    /// * `position` - Position [x, y] in pixels
    /// * `color` - Text color [r, g, b, a]
    pub fn render_sdf_text(
        &mut self,
        text: &str,
        font_size: f32,
        target_size: f32,
        position: [f32; 2],
        color: [f32; 4],
    ) {
        let line_height = font_size * 1.2;
        let buffer = self.text_renderer.create_buffer(text, font_size, line_height);
        let instances = self.text_renderer.prepare_buffer_sdf(
            &buffer,
            &mut self.sdf_atlas,
            &self.sdf_generator,
            self.ctx.queue(),
            position,
            color,
            target_size,
        );

        self.ctx.render_sdf_text(
            &instances,
            &self.sdf_atlas_bind_group,
            self.sdf_atlas.size(),
            self.sdf_generator.range(),
            None,
        );
    }

    /// Renders SDF text with styled effects.
    ///
    /// # Arguments
    /// * `text` - The text to render
    /// * `font_size` - Base font size (for layout calculation)
    /// * `target_size` - Actual display size in pixels
    /// * `position` - Position [x, y] in pixels
    /// * `style` - Text styling options
    pub fn render_sdf_styled_text(
        &mut self,
        text: &str,
        font_size: f32,
        target_size: f32,
        position: [f32; 2],
        style: crate::text::TextStyle,
    ) {
        let line_height = font_size * 1.2;
        let buffer = self.text_renderer.create_buffer(text, font_size, line_height);
        let instances = self.text_renderer.prepare_buffer_sdf_styled(
            &buffer,
            &mut self.sdf_atlas,
            &self.sdf_generator,
            self.ctx.queue(),
            position,
            style,
            target_size,
        );

        self.ctx.render_sdf_text(
            &instances,
            &self.sdf_atlas_bind_group,
            self.sdf_atlas.size(),
            self.sdf_generator.range(),
            None,
        );
    }

    /// Returns a mutable reference to the SDF atlas.
    pub fn sdf_atlas_mut(&mut self) -> &mut crate::text::SdfAtlas {
        &mut self.sdf_atlas
    }

    /// Returns a reference to the SDF generator.
    pub fn sdf_generator(&self) -> &crate::text::SdfGenerator {
        &self.sdf_generator
    }
}
