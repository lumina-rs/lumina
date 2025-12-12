//! Render graph and pass management.
//!
//! The compositor orchestrates the rendering process:
//! - Building the render graph from the view hierarchy
//! - Managing render passes (scene, blur, composite)
//! - Handling offscreen render targets
//! - Text rendering on top of effects

use crate::backend::buffers::{QuadInstance, TextInstance};
use crate::backend::pipelines::{BlitPipeline, BlurPipeline, SdfPipeline, TextPipeline, TextUniforms, Uniforms};
use crate::backend::render_targets::RenderTargetManager;

/// Configuration for glass/blur effects.
#[derive(Debug, Clone, Copy)]
pub struct GlassConfig {
    /// Blur strength (sigma). Higher values = more blur.
    pub blur_sigma: f32,
    /// Downsample factor for blur (0.5 = half size, 0.25 = quarter).
    /// Lower values improve performance but reduce quality.
    pub downsample_factor: f32,
    /// Tint color applied to blurred background (RGBA).
    pub tint: [f32; 4],
}

impl Default for GlassConfig {
    fn default() -> Self {
        Self {
            blur_sigma: 12.0,
            downsample_factor: 0.5,
            tint: [1.0, 1.0, 1.0, 0.8],
        }
    }
}

/// The compositor orchestrates rendering passes.
///
/// It manages the multi-pass rendering pipeline:
/// 1. Scene pass: Render opaque content to scene target
/// 2. Downsample: Copy scene to blur target (at reduced resolution)
/// 3. Blur horizontal: Apply horizontal Gaussian blur
/// 4. Blur vertical: Apply vertical Gaussian blur
/// 5. Composite: Blend blurred background with glass elements and foreground
/// 6. Text pass: Render text on top of everything
pub struct Compositor {
    /// Render target manager for offscreen textures
    render_targets: Option<RenderTargetManager>,
    /// Blur pipeline
    blur_pipeline: Option<BlurPipeline>,
    /// Blit/composite pipeline
    blit_pipeline: Option<BlitPipeline>,
    /// Text rendering pipeline
    text_pipeline: Option<TextPipeline>,
    /// Glass effect configuration
    glass_config: GlassConfig,
    /// Whether glass effects are enabled
    glass_enabled: bool,
    /// Cached surface format
    surface_format: Option<wgpu::TextureFormat>,
}

impl Compositor {
    /// Creates a new compositor.
    pub fn new() -> Self {
        Self {
            render_targets: None,
            blur_pipeline: None,
            blit_pipeline: None,
            text_pipeline: None,
            glass_config: GlassConfig::default(),
            glass_enabled: true,
            surface_format: None,
        }
    }

    /// Initializes GPU resources for the compositor.
    ///
    /// This must be called before rendering with glass effects.
    pub fn initialize(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
    ) {
        self.surface_format = Some(surface_format);

        self.render_targets = Some(RenderTargetManager::new(
            device,
            width,
            height,
            surface_format,
            self.glass_config.downsample_factor,
        ));

        self.blur_pipeline = Some(BlurPipeline::new(device, surface_format));
        self.blit_pipeline = Some(BlitPipeline::new(device, surface_format));
        self.text_pipeline = Some(TextPipeline::new(device, queue, surface_format));
    }

    /// Returns a reference to the text pipeline.
    pub fn text_pipeline(&self) -> Option<&TextPipeline> {
        self.text_pipeline.as_ref()
    }

    /// Returns whether the compositor has been initialized.
    pub fn is_initialized(&self) -> bool {
        self.render_targets.is_some()
    }

    /// Handles window resize by recreating render targets.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if let Some(ref mut targets) = self.render_targets {
            targets.resize(device, width, height);
        }
    }

    /// Enables or disables glass effects.
    pub fn set_glass_enabled(&mut self, enabled: bool) {
        self.glass_enabled = enabled;
    }

    /// Returns whether glass effects are enabled.
    pub fn glass_enabled(&self) -> bool {
        self.glass_enabled
    }

    /// Sets the glass effect configuration.
    pub fn set_glass_config(&mut self, config: GlassConfig) {
        self.glass_config = config;
    }

    /// Returns the current glass configuration.
    pub fn glass_config(&self) -> &GlassConfig {
        &self.glass_config
    }

    /// Returns a reference to the render target manager.
    pub fn render_targets(&self) -> Option<&RenderTargetManager> {
        self.render_targets.as_ref()
    }

    /// Renders a frame with glass effects.
    ///
    /// This implements the full multi-pass pipeline:
    /// 1. Render background content to scene target
    /// 2. Downsample and blur
    /// 3. Composite blurred background with glass elements
    /// 4. Render foreground content
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `device` - WGPU device
    /// * `queue` - WGPU queue
    /// * `output_view` - The final render target (usually the surface texture)
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `background_instances` - Instances to render as background (will be blurred)
    /// * `foreground_instances` - Instances to render on top (won't be blurred)
    /// * `clear_color` - Background clear color
    /// * `time` - Current time for animated effects
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_glass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        background_instances: &[QuadInstance],
        foreground_instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
    ) {
        let Some(ref targets) = self.render_targets else {
            return;
        };
        let Some(ref blur_pipeline) = self.blur_pipeline else {
            return;
        };
        let Some(ref blit_pipeline) = self.blit_pipeline else {
            return;
        };

        let (width, height) = targets.size();
        let (blur_width, blur_height) = targets.blur_size();

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Upload instance data (background)
        if !background_instances.is_empty() {
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(background_instances));
        }

        // Pass 1: Render background to scene target
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Pass (Background)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.scene.view,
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

            if !background_instances.is_empty() {
                render_pass.set_pipeline(sdf_pipeline.pipeline());
                render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
                render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
                render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
                render_pass.draw(0..6, 0..background_instances.len() as u32);
            }
        }

        // Pass 2: Downsample scene to blur_a
        blit_pipeline.encode_copy(
            encoder,
            queue,
            device,
            &targets.scene.view,
            &targets.blur_a.view,
            [1.0, 1.0, 1.0, 1.0],
            true,
        );

        // Pass 3: Horizontal blur (blur_a -> blur_b)
        blur_pipeline.encode_horizontal_pass(
            encoder,
            queue,
            device,
            &targets.blur_a.view,
            &targets.blur_b.view,
            blur_width,
            blur_height,
            self.glass_config.blur_sigma,
        );

        // Pass 4: Vertical blur (blur_b -> blur_a)
        blur_pipeline.encode_vertical_pass(
            encoder,
            queue,
            device,
            &targets.blur_b.view,
            &targets.blur_a.view,
            blur_width,
            blur_height,
            self.glass_config.blur_sigma,
        );

        // Pass 5: Composite blurred result to output with tint
        blit_pipeline.encode_copy(
            encoder,
            queue,
            device,
            &targets.blur_a.view,
            output_view,
            self.glass_config.tint,
            true,
        );

        // Pass 6: Render foreground on top
        if !foreground_instances.is_empty() {
            // Upload foreground instance data
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(foreground_instances));

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Pass (Foreground)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load, // Don't clear, blend on top
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..foreground_instances.len() as u32);
        }
    }

    /// Simple render without glass effects (direct to output).
    ///
    /// This is the fast path when glass is disabled.
    pub fn render_simple(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
        viewport_size: (u32, u32),
    ) {
        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [viewport_size.0 as f32, viewport_size.1 as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Upload instance data
        if !instances.is_empty() {
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(instances));
        }

        // Single pass render
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Simple Render Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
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
            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..instances.len() as u32);
        }
    }

    /// Renders text on top of existing content.
    ///
    /// This should be called after other rendering passes to ensure text
    /// appears on top of all effects.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `queue` - WGPU queue
    /// * `output_view` - The render target
    /// * `atlas_view` - The glyph atlas texture view
    /// * `instance_buffer` - Buffer containing text instances
    /// * `instances` - Text instances to render
    /// * `viewport_size` - Current viewport dimensions
    #[allow(clippy::too_many_arguments)]
    pub fn render_text(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        atlas_view: &wgpu::TextureView,
        instance_buffer: &wgpu::Buffer,
        instances: &[TextInstance],
        viewport_size: (u32, u32),
    ) {
        let Some(ref text_pipeline) = self.text_pipeline else {
            return;
        };

        if instances.is_empty() {
            return;
        }

        // Update text uniforms
        let uniforms = TextUniforms {
            viewport_size: [viewport_size.0 as f32, viewport_size.1 as f32],
            _padding: [0.0, 0.0],
        };
        text_pipeline.update_uniforms(queue, &uniforms);

        // Upload instance data
        queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(instances));

        // Create atlas bind group
        let atlas_bind_group = text_pipeline.create_atlas_bind_group(device, atlas_view);

        // Render pass
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Text Render Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load, // Don't clear, blend on top
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(0, text_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..instances.len() as u32);
    }
}

impl Default for Compositor {
    fn default() -> Self {
        Self::new()
    }
}
