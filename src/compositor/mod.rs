//! Render graph and pass management.
//!
//! The compositor orchestrates the rendering process:
//! - Building the render graph from the view hierarchy
//! - Managing render passes (scene, blur, composite)
//! - Handling offscreen render targets
//! - Text rendering on top of effects
//! - Automatic HiDPI scaling from logical to physical coordinates
//!
//! # HiDPI Support
//!
//! The compositor supports HiDPI/Retina displays transparently. Set the scale
//! factor once via [`Compositor::set_scale_factor`], and all rendering methods
//! will automatically scale coordinates from logical to physical pixels.
//!
//! ## Important: Both Compositor and TextRenderer Need Scale Factor
//!
//! If you're rendering text, you must set the scale factor on **both** the
//! compositor and the text renderer to ensure consistent scaling:
//!
//! ```ignore
//! // Setup (once, when creating renderers)
//! let scale = window.scale_factor() as f32;
//!
//! // IMPORTANT: Set scale factor on BOTH compositor and text renderer
//! compositor.set_scale_factor(scale);
//! text_renderer.set_scale_factor(scale);
//!
//! // In render loop - work entirely in logical coordinates
//! let (w, h) = compositor.logical_size();
//! let quad = QuadInstance::new()
//!     .at(24.0, 24.0)           // logical pixels
//!     .size(w - 48.0, 100.0);   // logical pixels
//! compositor.render(...)?;  // returns Result, scaling handled automatically
//! ```
//!
//! If you forget to set the scale factor on the text renderer, text will
//! appear at the wrong size on HiDPI displays.

use crate::backend::buffers::{QuadInstance, TextInstance};
use crate::backend::pipelines::{BlitCopyParams, BlitPipeline, BlurPassParams, BlurPipeline, SdfPipeline, TextPipeline, TextUniforms, Uniforms};
use crate::backend::render_targets::RenderTargetManager;

/// Errors that can occur during compositor operations.
#[derive(Debug, thiserror::Error)]
pub enum CompositorError {
    /// The compositor has not been initialized.
    ///
    /// Call [`Compositor::initialize`] before attempting to render.
    #[error("Compositor not initialized - call initialize(device, queue, width, height, format) first")]
    NotInitialized,

    /// The compositor has zero physical size.
    ///
    /// This typically means [`Compositor::initialize`] was not called, or
    /// the window has been minimized to zero size.
    #[error("Compositor has zero size - call initialize() or check window is not minimized")]
    ZeroSize,

    /// The text pipeline is not available.
    ///
    /// Call [`Compositor::initialize`] to set up the text pipeline.
    #[error("Text pipeline not initialized - call initialize() first")]
    TextPipelineNotInitialized,
}

/// Configuration for backdrop blur effects.
///
/// This controls the multi-pass blur applied to content behind UI elements,
/// similar to CSS `backdrop-filter: blur()`.
#[derive(Debug, Clone, Copy)]
pub struct BackdropConfig {
    /// Blur strength (sigma). Higher values = more blur.
    pub blur_sigma: f32,
    /// Downsample factor for blur (0.5 = half size, 0.25 = quarter).
    /// Lower values improve performance but reduce quality.
    pub downsample_factor: f32,
    /// Tint color applied to blurred background (RGBA).
    pub tint: [f32; 4],
    /// Number of blur passes. Defaults to 1.
    /// Dual-pass (2) provides higher quality, similar to Apple OS blur.
    pub pass_count: u32,
}

impl Default for BackdropConfig {
    fn default() -> Self {
        Self {
            blur_sigma: 12.0,
            downsample_factor: 0.5,
            tint: [1.0, 1.0, 1.0, 0.8],
            pass_count: 1,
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
/// 5. Composite: Blend blurred background with foreground elements
/// 6. Text pass: Render text on top of everything
///
/// # HiDPI Support
///
/// All coordinates passed to render methods are expected to be in **logical pixels**.
/// The compositor automatically scales them to physical pixels based on the configured
/// scale factor. This means you can write UI code once and it works correctly on
/// both standard and HiDPI displays.
///
/// # Performance: Buffer Pooling
///
/// The compositor maintains reusable buffers for HiDPI instance scaling to avoid
/// per-frame Vec allocations. This significantly reduces allocation overhead at
/// high refresh rates (120Hz+).
pub struct Compositor {
    /// Render target manager for offscreen textures
    render_targets: Option<RenderTargetManager>,
    /// Blur pipeline
    blur_pipeline: Option<BlurPipeline>,
    /// Blit/composite pipeline
    blit_pipeline: Option<BlitPipeline>,
    /// Text rendering pipeline
    text_pipeline: Option<TextPipeline>,
    /// Backdrop blur effect configuration
    backdrop_config: BackdropConfig,
    /// Whether backdrop blur effects are enabled
    backdrop_enabled: bool,
    /// Cached surface format
    surface_format: Option<wgpu::TextureFormat>,
    /// Physical viewport size in pixels
    physical_size: (u32, u32),
    /// Display scale factor (1.0 = standard, 2.0 = Retina)
    scale_factor: f32,
    /// Reusable buffer for scaled quad instances (avoids per-frame allocations)
    scaled_quad_buffer: Vec<QuadInstance>,
    /// Reusable buffer for scaled text instances (avoids per-frame allocations)
    scaled_text_buffer: Vec<TextInstance>,
}

impl Compositor {
    /// Creates a new compositor.
    pub fn new() -> Self {
        Self {
            render_targets: None,
            blur_pipeline: None,
            blit_pipeline: None,
            text_pipeline: None,
            backdrop_config: BackdropConfig::default(),
            backdrop_enabled: true,
            surface_format: None,
            physical_size: (0, 0),
            scale_factor: 1.0,
            scaled_quad_buffer: Vec::new(),
            scaled_text_buffer: Vec::new(),
        }
    }

    // =========================================================================
    // HiDPI / Display Configuration
    // =========================================================================

    /// Sets the display scale factor for HiDPI rendering.
    ///
    /// On HiDPI/Retina displays, this is typically 2.0. Get this value from
    /// `window.scale_factor()`.
    ///
    /// Once set, all render methods will automatically scale logical coordinates
    /// to physical pixels. This allows you to work entirely in logical coordinates
    /// (e.g., `padding = 24.0`) without manual scaling.
    ///
    /// # Example
    /// ```ignore
    /// let scale = window.scale_factor() as f32;
    /// compositor.set_scale_factor(scale);
    /// ```
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = scale.max(0.001); // Prevent division by zero
    }

    /// Returns the current display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Returns the logical viewport size.
    ///
    /// This is the physical size divided by the scale factor. Use this for
    /// all layout calculations to ensure your UI scales correctly on HiDPI
    /// displays.
    ///
    /// # Example
    /// ```ignore
    /// let (w, h) = compositor.logical_size();
    /// let padding = 24.0;
    /// let content_width = w - padding * 2.0;
    /// ```
    pub fn logical_size(&self) -> (f32, f32) {
        (
            self.physical_size.0 as f32 / self.scale_factor,
            self.physical_size.1 as f32 / self.scale_factor,
        )
    }

    /// Returns the physical viewport size in pixels.
    pub fn physical_size(&self) -> (u32, u32) {
        self.physical_size
    }

    /// Converts physical coordinates to logical coordinates.
    ///
    /// Use this for mouse/touch events, which are typically reported in
    /// physical pixels.
    ///
    /// # Example
    /// ```ignore
    /// // In mouse event handler:
    /// let (lx, ly) = compositor.to_logical(physical_x, physical_y);
    /// // Now use lx, ly for hit testing against logical UI coordinates
    /// ```
    #[inline]
    pub fn to_logical(&self, physical_x: f32, physical_y: f32) -> (f32, f32) {
        (
            physical_x / self.scale_factor,
            physical_y / self.scale_factor,
        )
    }

    // =========================================================================
    // Initialization & Configuration
    // =========================================================================

    /// Initializes GPU resources for the compositor.
    ///
    /// This must be called before rendering with backdrop blur effects. The `width` and
    /// `height` parameters should be the **physical** pixel dimensions of the
    /// render target (i.e., from `window.inner_size()`).
    pub fn initialize(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
    ) {
        self.surface_format = Some(surface_format);
        self.physical_size = (width, height);

        self.render_targets = Some(RenderTargetManager::new(
            device,
            width,
            height,
            surface_format,
            self.backdrop_config.downsample_factor,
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
    ///
    /// The `width` and `height` should be **physical** pixel dimensions.
    /// This also clears all bind group caches since render targets change.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.physical_size = (width, height);
        if let Some(ref mut targets) = self.render_targets {
            targets.resize(device, width, height);
        }
        // Clear bind group caches since texture views have changed
        self.clear_bind_group_caches();
    }

    /// Enables or disables backdrop blur effects.
    pub fn set_backdrop_enabled(&mut self, enabled: bool) {
        self.backdrop_enabled = enabled;
    }

    /// Returns whether backdrop blur effects are enabled.
    pub fn backdrop_enabled(&self) -> bool {
        self.backdrop_enabled
    }

    /// Sets the backdrop blur effect configuration.
    pub fn set_backdrop_config(&mut self, config: BackdropConfig) {
        self.backdrop_config = config;
    }

    /// Returns the current backdrop configuration.
    pub fn backdrop_config(&self) -> &BackdropConfig {
        &self.backdrop_config
    }

    /// Returns a reference to the render target manager.
    pub fn render_targets(&self) -> Option<&RenderTargetManager> {
        self.render_targets.as_ref()
    }

    /// Renders a frame with backdrop blur effects.
    ///
    /// This implements the full multi-pass pipeline:
    /// 1. Render background content to scene target
    /// 2. Downsample and blur
    /// 3. Composite blurred background with foreground elements
    /// 4. Render foreground content
    ///
    /// All instance coordinates should be in **logical pixels**. The compositor
    /// automatically scales them to physical pixels based on the configured
    /// scale factor.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `device` - WGPU device
    /// * `queue` - WGPU queue
    /// * `output_view` - The final render target (usually the surface texture)
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `background_instances` - Instances to render as background (will be blurred), in logical pixels
    /// * `foreground_instances` - Instances to render on top (won't be blurred), in logical pixels
    /// * `clear_color` - Background clear color
    /// * `time` - Current time for animated effects
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if [`initialize`](Self::initialize)
    /// has not been called.
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_backdrop(
        &mut self,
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
    ) -> Result<(), CompositorError> {
        let targets = self.render_targets.as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let blur_pipeline = self.blur_pipeline.as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let blit_pipeline = self.blit_pipeline.as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let (width, height) = targets.size();
        let (blur_width, blur_height) = targets.blur_size();
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms (always use physical size)
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload background instance data using reusable buffer
        let bg_count = background_instances.len();
        if bg_count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(background_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(background_instances));
            }
        }

        // Store view refs for use after borrow ends
        let scene_view = &targets.scene.view;
        let blur_a_view = &targets.blur_a.view;
        let blur_b_view = &targets.blur_b.view;

        // Pass 1: Render background to scene target
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Pass (Background)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: scene_view,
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

            if bg_count > 0 {
                render_pass.set_pipeline(sdf_pipeline.pipeline());
                render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
                render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
                render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
                render_pass.draw(0..6, 0..bg_count as u32);
            }
        }

        // Pass 2: Downsample scene to blur_a
        blit_pipeline.encode_copy(
            encoder,
            queue,
            device,
            &BlitCopyParams {
                source: scene_view,
                target: blur_a_view,
                tint: [1.0, 1.0, 1.0, 1.0],
                clear: true,
            },
        );

        // Pass 3 & 4: Blur passes (Horizontal + Vertical)
        for _ in 0..self.backdrop_config.pass_count {
            // Pass 3: Horizontal blur (blur_a -> blur_b)
            blur_pipeline.encode_horizontal_pass(
                encoder,
                queue,
                device,
                &BlurPassParams {
                    source: blur_a_view,
                    target: blur_b_view,
                    width: blur_width,
                    height: blur_height,
                    sigma: self.backdrop_config.blur_sigma,
                },
            );

            // Pass 4: Vertical blur (blur_b -> blur_a)
            blur_pipeline.encode_vertical_pass(
                encoder,
                queue,
                device,
                &BlurPassParams {
                    source: blur_b_view,
                    target: blur_a_view,
                    width: blur_width,
                    height: blur_height,
                    sigma: self.backdrop_config.blur_sigma,
                },
            );
        }

        // Pass 5: Composite blurred result to output with tint
        blit_pipeline.encode_copy(
            encoder,
            queue,
            device,
            &BlitCopyParams {
                source: blur_a_view,
                target: output_view,
                tint: self.backdrop_config.tint,
                clear: true,
            },
        );

        // Pass 6: Render foreground on top
        let fg_count = foreground_instances.len();
        if fg_count > 0 {
            // Scale and upload foreground instance data using reusable buffer
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(foreground_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(foreground_instances));
            }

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
            render_pass.draw(0..6, 0..fg_count as u32);
        }

        Ok(())
    }

    /// Renders shapes to the output, clearing the framebuffer first.
    ///
    /// This is the primary render method for most use cases. It clears the
    /// framebuffer to `clear_color` and renders all instances on top.
    ///
    /// All instance coordinates should be in **logical pixels**. The compositor
    /// automatically scales them to physical pixels based on the configured
    /// scale factor.
    ///
    /// For rendering overlays on top of existing content (without clearing),
    /// use [`render_overlay`](Self::render_overlay) instead.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `queue` - WGPU queue
    /// * `output_view` - The render target (usually the surface texture)
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `instances` - Quad instances in logical pixels
    /// * `clear_color` - Background clear color
    /// * `time` - Current time for animated effects
    /// * `texture_bind_group` - Optional custom texture bind group from [`TextureManager`]
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::ZeroSize`] if the compositor has not been
    /// initialized or has zero dimensions.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
        texture_bind_group: Option<&wgpu::BindGroup>,
    ) -> Result<(), CompositorError> {
        if self.physical_size == (0, 0) {
            return Err(CompositorError::ZeroSize);
        }

        let (width, height) = self.physical_size;
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms (always use physical size)
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload instance data using reusable buffer
        let count = instances.len();
        if count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer.extend(instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(instances));
            }
        }

        // Primary render pass - clears framebuffer
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Primary Render Pass"),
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

        if count > 0 {
            let tex_bind_group = texture_bind_group
                .unwrap_or_else(|| sdf_pipeline.dummy_texture_bind_group());
            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, tex_bind_group, &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..count as u32);
        }

        Ok(())
    }

    /// Renders shapes on top of existing content without clearing.
    ///
    /// Use this for overlay elements like debug visualizations, inspector overlays,
    /// or any content that should blend on top of an already-rendered scene.
    /// Unlike [`render`](Self::render), this preserves existing framebuffer content.
    ///
    /// All instance coordinates should be in **logical pixels**. The compositor
    /// automatically scales them to physical pixels based on the configured
    /// scale factor.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `queue` - WGPU queue
    /// * `output_view` - The render target (usually the surface texture)
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `instances` - Quad instances in logical pixels
    /// * `time` - Current time for animated effects
    /// * `texture_bind_group` - Optional custom texture bind group
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::ZeroSize`] if the compositor has not been
    /// initialized or has zero dimensions.
    #[allow(clippy::too_many_arguments)]
    pub fn render_overlay(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        instances: &[QuadInstance],
        time: f32,
        texture_bind_group: Option<&wgpu::BindGroup>,
    ) -> Result<(), CompositorError> {
        if self.physical_size == (0, 0) {
            return Err(CompositorError::ZeroSize);
        }

        if instances.is_empty() {
            return Ok(());
        }

        let (width, height) = self.physical_size;
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms (always use physical size)
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload instance data using reusable buffer
        let count = instances.len();
        if needs_scaling {
            self.scaled_quad_buffer.clear();
            self.scaled_quad_buffer.extend(instances.iter().map(|i| i.scaled(scale)));
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_quad_buffer));
        } else {
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(instances));
        }

        // Overlay pass - Load existing content, don't clear
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Overlay Render Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load, // Preserve existing content
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        let tex_bind_group = texture_bind_group
            .unwrap_or_else(|| sdf_pipeline.dummy_texture_bind_group());
        render_pass.set_pipeline(sdf_pipeline.pipeline());
        render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, tex_bind_group, &[]);
        render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..count as u32);

        Ok(())
    }

    /// Renders text on top of existing content.
    ///
    /// This should be called after other rendering passes to ensure text
    /// appears on top of all effects. All instance coordinates should be in
    /// **logical pixels**. The compositor automatically scales them to physical
    /// pixels based on the configured scale factor.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `device` - WGPU device
    /// * `queue` - WGPU queue
    /// * `output_view` - The render target
    /// * `atlas_view` - The glyph atlas texture view
    /// * `instance_buffer` - Buffer containing text instances
    /// * `instances` - Text instances in logical pixels
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::TextPipelineNotInitialized`] if
    /// [`initialize`](Self::initialize) has not been called.
    #[allow(clippy::too_many_arguments)]
    pub fn render_text(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        atlas_view: &wgpu::TextureView,
        instance_buffer: &wgpu::Buffer,
        instances: &[TextInstance],
    ) -> Result<(), CompositorError> {
        let text_pipeline = self.text_pipeline.as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;

        if instances.is_empty() {
            return Ok(());
        }

        let (width, height) = self.physical_size;
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update text uniforms (always use physical size)
        let uniforms = TextUniforms {
            viewport_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        };
        text_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload instance data using reusable buffer
        let count = instances.len();
        if needs_scaling {
            self.scaled_text_buffer.clear();
            self.scaled_text_buffer.extend(instances.iter().map(|i| i.scaled(scale)));
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&self.scaled_text_buffer));
        } else {
            queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(instances));
        }

        // Ensure atlas bind group is cached (returns key for lookup)
        let cache_key = text_pipeline.ensure_atlas_bind_group_cached(device, atlas_view);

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
        // Borrow cache for reading during render pass
        let atlas_bind_group = text_pipeline.get_cached_atlas_bind_group(cache_key);
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..count as u32);

        Ok(())
    }

    /// Clears all pipeline bind group caches.
    ///
    /// Call this when render targets are resized or recreated to avoid
    /// holding references to stale texture views.
    pub fn clear_bind_group_caches(&mut self) {
        if let Some(blur) = &mut self.blur_pipeline {
            blur.clear_bind_group_cache();
        }
        if let Some(blit) = &mut self.blit_pipeline {
            blit.clear_bind_group_cache();
        }
        if let Some(text) = &mut self.text_pipeline {
            text.clear_bind_group_cache();
        }
    }
}

impl Default for Compositor {
    fn default() -> Self {
        Self::new()
    }
}

// === Inspector Integration (dev-tools feature) ===

#[cfg(feature = "dev-tools")]
impl Compositor {
    /// Renders the inspector overlay in a single call.
    ///
    /// This is a convenience method that combines all inspector rendering:
    /// 1. Element bounds/padding/margin visualization
    /// 2. Badge indicator (top-left)
    /// 3. Help panel background (bottom-left)
    ///
    /// For text rendering (badge text, help text), you'll need to call your
    /// text renderer separately using `inspector.badge_text()` and
    /// `inspector.help_text()`.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `queue` - WGPU queue
    /// * `output_view` - The render target
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `view_tree` - The ViewTree for hit-testing and bounds
    /// * `inspector` - The inspector instance
    /// * `time` - Current time for animated effects
    ///
    /// # Returns
    /// The number of quads rendered, or an error.
    ///
    /// # Example
    /// ```ignore
    /// // After rendering your main scene:
    /// if inspector.is_enabled() {
    ///     compositor.render_inspector_overlay(
    ///         &mut encoder, &queue, &view, &sdf_pipeline,
    ///         &instance_buffer, &view_tree, &inspector, time,
    ///     )?;
    ///
    ///     // Optionally render inspector text
    ///     // (badge_text, help_text - requires text renderer)
    /// }
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub fn render_inspector_overlay(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        view_tree: &crate::layout::ViewTree,
        inspector: &crate::tools::Inspector,
        time: f32,
    ) -> Result<usize, CompositorError> {
        if !inspector.is_enabled() {
            return Ok(0);
        }

        let (_, viewport_height) = self.logical_size();
        let mut quads = Vec::new();

        // Add element visualization (bounds, padding, margin)
        quads.extend(inspector.render(view_tree));

        // Add badge
        if let Some(badge) = inspector.render_badge(10.0, 10.0) {
            quads.push(badge);
        }

        // Add help panel
        let (hx, hy, hw, hh) = inspector.help_panel_bounds(viewport_height);
        if let Some(panel) = inspector.render_help_panel(hx, hy, hw, hh) {
            quads.push(panel);
        }

        let count = quads.len();
        if count > 0 {
            self.render_overlay(
                encoder,
                queue,
                output_view,
                sdf_pipeline,
                instance_buffer,
                &quads,
                time,
                None,
            )?;
        }

        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compositor_error_not_initialized_display() {
        let error = CompositorError::NotInitialized;
        let msg = format!("{}", error);
        assert!(msg.contains("not initialized"));
        assert!(msg.contains("initialize"));
    }

    #[test]
    fn compositor_error_zero_size_display() {
        let error = CompositorError::ZeroSize;
        let msg = format!("{}", error);
        assert!(msg.contains("zero size"));
    }

    #[test]
    fn compositor_error_text_pipeline_display() {
        let error = CompositorError::TextPipelineNotInitialized;
        let msg = format!("{}", error);
        assert!(msg.contains("Text pipeline"));
    }

    #[test]
    fn compositor_new_is_not_initialized() {
        let compositor = Compositor::new();
        assert!(!compositor.is_initialized());
    }

    #[test]
    fn compositor_new_has_zero_size() {
        let compositor = Compositor::new();
        assert_eq!(compositor.physical_size(), (0, 0));
        assert_eq!(compositor.logical_size(), (0.0, 0.0));
    }

    #[test]
    fn compositor_default_scale_factor() {
        let compositor = Compositor::new();
        assert!((compositor.scale_factor() - 1.0).abs() < 0.001);
    }

    #[test]
    fn compositor_set_scale_factor() {
        let mut compositor = Compositor::new();
        compositor.set_scale_factor(2.0);
        assert!((compositor.scale_factor() - 2.0).abs() < 0.001);
    }

    #[test]
    fn compositor_scale_factor_clamps_to_positive() {
        let mut compositor = Compositor::new();
        compositor.set_scale_factor(0.0);
        assert!(compositor.scale_factor() > 0.0);
        compositor.set_scale_factor(-1.0);
        assert!(compositor.scale_factor() > 0.0);
    }

    #[test]
    fn compositor_backdrop_config_default() {
        let compositor = Compositor::new();
        assert!(compositor.backdrop_enabled());
        assert_eq!(compositor.backdrop_config().pass_count, 1);
    }

    #[test]
    fn compositor_toggle_backdrop() {
        let mut compositor = Compositor::new();
        compositor.set_backdrop_enabled(false);
        assert!(!compositor.backdrop_enabled());
        compositor.set_backdrop_enabled(true);
        assert!(compositor.backdrop_enabled());
    }
}
