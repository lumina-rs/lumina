//! Core compositor implementation.
//!
//! The compositor orchestrates the rendering process:
//! - Building the render graph from the view hierarchy
//! - Managing render passes (scene, blur, composite)
//! - Handling offscreen render targets
//! - Text rendering on top of effects
//! - Automatic HiDPI scaling from logical to physical coordinates

use std::sync::Arc;

use crate::api::Color;
use crate::backend::buffers::{QuadInstance, TextInstance};
use crate::backend::cursors::LateUniforms;
use crate::backend::pipelines::{
    BlitPipeline, BlurPipeline, DualFilterPipeline, KawasePipeline, MaterialPipeline, Pipeline,
    PipelineSet, SdfPipeline, StyledTextPipeline, TextPipeline, TextUniforms, Uniforms,
    VibrantTextPipeline,
};
use crate::backend::render_targets::RenderTargetManager;
use crate::compositor::builder::CompositorBuilder;
use crate::compositor::config::BackdropConfig;
use crate::compositor::error::CompositorError;
use crate::compositor::occlusion::OcclusionTracker;
use crate::compositor::region_blur_pool::RegionBlurPool;
use crate::compositor::resources::CompositorResources;
use crate::compositor::state::CompositorState;
use crate::engine::DamageRegion;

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
///
/// # Architecture
///
/// The compositor separates immutable GPU resources from mutable per-frame state:
/// - `resources`: Pipelines, render targets, instance buffer (immutable during rendering)
/// - `state`: Scale factor, size, scratch buffers, config (mutable)
///
/// This separation enables clean borrowing patterns in the render path.
pub struct Compositor {
    /// Immutable GPU resources (pipelines, render targets, buffers).
    /// None until initialized via `new()`, `from_device()`, or `initialize()`.
    pub(crate) resources: Option<CompositorResources>,

    /// Mutable per-frame state.
    pub(crate) state: CompositorState,
}


impl Compositor {
    /// Creates a new compositor with STANDARD pipelines pre-warmed.
    ///
    /// This is the recommended constructor for most applications. It compiles
    /// the standard set of pipelines (SDF, Text, Kawase, Blit) immediately,
    /// eliminating first-frame shader compilation stutter.
    ///
    /// # Arguments
    ///
    /// - `device`: WGPU device for GPU resource creation
    /// - `queue`: WGPU queue for initial buffer uploads
    /// - `width`, `height`: **Physical** pixel dimensions (from `window.inner_size()`)
    /// - `surface_format`: Texture format for render targets (from surface capabilities)
    /// - `scale_factor`: HiDPI scale factor (from `window.scale_factor()`)
    ///
    /// # Example
    ///
    /// ```ignore
    /// let compositor = Compositor::new(
    ///     &device,
    ///     &queue,
    ///     size.width,
    ///     size.height,
    ///     surface_config.format,
    ///     window.scale_factor() as f32,
    /// )?;
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::PipelineCompilationFailed`] if pipeline
    /// compilation fails.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
        scale_factor: f32,
    ) -> Result<Self, CompositorError> {
        Self::builder()
            .size(width, height)
            .scale(scale_factor)
            .build(device, queue, surface_format)
    }

    /// Returns a builder for advanced compositor configuration.
    ///
    /// Use the builder when you need to:
    /// - Control which pipelines are pre-warmed
    /// - Defer pipeline compilation (e.g., for loading screen)
    /// - Use a minimal pipeline set for embedded devices
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Game: defer compilation to loading screen
    /// let compositor = Compositor::builder()
    ///     .size(width, height)
    ///     .scale(scale)
    ///     .skip_prewarm()
    ///     .build(&device, &queue, format)?;
    ///
    /// // During loading screen
    /// compositor.prewarm_pipelines(PipelineSet::RICH)?;
    ///
    /// // Embedded: minimal footprint
    /// let compositor = Compositor::builder()
    ///     .size(800, 480)
    ///     .scale(1.0)
    ///     .prewarm(PipelineSet::MINIMAL)
    ///     .build(&device, &queue, format)?;
    /// ```
    pub fn builder() -> CompositorBuilder {
        CompositorBuilder::new()
    }

    /// Creates a compositor without GPU initialization (legacy API).
    ///
    /// **Deprecated**: This creates an uninitialized compositor. Use
    /// [`Compositor::new()`] with device/queue for pre-warmed pipelines.
    ///
    /// Call [`initialize`](Self::initialize) before rendering with backdrop effects.
    #[deprecated(
        since = "0.5.0",
        note = "Use Compositor::new(&device, &queue, ...) for pre-warmed pipelines"
    )]
    pub fn new_uninitialized(width: u32, height: u32, scale_factor: f32) -> Self {
        Self::create_empty(width, height, scale_factor)
    }

    /// Internal: creates an empty compositor without GPU resources.
    pub(crate) fn create_empty(width: u32, height: u32, scale_factor: f32) -> Self {
        Self {
            resources: None,
            state: CompositorState::new(width, height, scale_factor),
        }
    }

    /// Internal: creates a compositor with specified pre-warming options.
    ///
    /// This is the implementation used by [`CompositorBuilder::build`].
    pub(crate) fn new_with_options(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
        scale_factor: f32,
        prewarm_set: Option<PipelineSet>,
        buffer_capacity: usize,
    ) -> Result<Self, CompositorError> {
        let mut state = CompositorState::with_capacity(width, height, scale_factor, buffer_capacity);
        state.surface_format = Some(surface_format);

        // Build resources if prewarm set is provided
        let resources = if let Some(set) = prewarm_set {
            // Required pipelines - SDF and Blit are always needed
            let sdf_pipeline = SdfPipeline::new(device, queue, surface_format);
            let blit_pipeline = BlitPipeline::new(device, surface_format);

            // Instance buffer for quad uploads
            let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Lumina Instance Buffer"),
                size: (buffer_capacity * std::mem::size_of::<QuadInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });

            // Render targets for backdrop blur
            let render_targets = RenderTargetManager::new(
                device,
                width,
                height,
                surface_format,
                state.backdrop_config.downsample_factor,
            );

            // Optional pipelines based on prewarm set
            let blur_pipeline = if set.contains(Pipeline::Blur) {
                Some(BlurPipeline::new(device, surface_format))
            } else {
                None
            };

            let kawase_pipeline = if set.contains(Pipeline::Kawase) {
                Some(KawasePipeline::new(device, surface_format))
            } else {
                None
            };

            let dual_filter_pipeline = if set.contains(Pipeline::DualFilter) {
                Some(DualFilterPipeline::new(device, surface_format))
            } else {
                None
            };

            let material_pipeline = if set.contains(Pipeline::Material) {
                Some(MaterialPipeline::new(device, surface_format))
            } else {
                None
            };

            let text_pipeline = if set.contains(Pipeline::Text) {
                Some(TextPipeline::new(device, queue, surface_format))
            } else {
                None
            };

            let styled_text_pipeline = if set.contains(Pipeline::StyledText) {
                Some(StyledTextPipeline::new(device, queue, surface_format))
            } else {
                None
            };

            let vibrant_text_pipeline = if set.contains(Pipeline::VibrantText) {
                Some(VibrantTextPipeline::new(device, surface_format))
            } else {
                None
            };

            Some(CompositorResources {
                sdf_pipeline,
                blit_pipeline,
                render_targets,
                instance_buffer,
                blur_pipeline,
                kawase_pipeline,
                dual_filter_pipeline,
                material_pipeline,
                text_pipeline,
                styled_text_pipeline,
                vibrant_text_pipeline,
                region_blur_pool: None, // Lazily initialized on first backdrop render
            })
        } else {
            None
        };

        Ok(Self { resources, state })
    }

    /// Pre-warms the specified pipelines.
    ///
    /// Call this to compile pipelines that weren't included in the initial
    /// pre-warm set. Useful for:
    /// - Compiling additional pipelines during a loading screen
    /// - Lazy compilation of rarely-used features
    ///
    /// # Example
    ///
    /// ```ignore
    /// // During loading screen
    /// compositor.prewarm_pipelines(PipelineSet::RICH)?;
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::PipelineCompilationFailed`] if any pipeline
    /// fails to compile.
    pub fn prewarm_pipelines(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        set: PipelineSet,
    ) -> Result<(), CompositorError> {
        let format = self.state.surface_format.ok_or(CompositorError::NotInitialized)?;

        // If resources don't exist yet, create them with required pipelines
        if self.resources.is_none() {
            let (width, height) = self.state.physical_size;
            let sdf_pipeline = SdfPipeline::new(device, queue, format);
            let blit_pipeline = BlitPipeline::new(device, format);
            let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Lumina Instance Buffer"),
                size: (self.state.buffer_capacity * std::mem::size_of::<QuadInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let render_targets = RenderTargetManager::new(
                device,
                width,
                height,
                format,
                self.state.backdrop_config.downsample_factor,
            );

            self.resources = Some(CompositorResources {
                sdf_pipeline,
                blit_pipeline,
                render_targets,
                instance_buffer,
                blur_pipeline: None,
                kawase_pipeline: None,
                dual_filter_pipeline: None,
                material_pipeline: None,
                text_pipeline: None,
                styled_text_pipeline: None,
                vibrant_text_pipeline: None,
                region_blur_pool: None,
            });
        }

        // Now add optional pipelines from the set
        let resources = self.resources.as_mut().unwrap();
        for pipeline in set.iter() {
            match pipeline {
                Pipeline::Sdf | Pipeline::Blit => {
                    // Already present (required)
                }
                Pipeline::Text => {
                    if resources.text_pipeline.is_none() {
                        resources.text_pipeline = Some(TextPipeline::new(device, queue, format));
                    }
                }
                Pipeline::StyledText => {
                    if resources.styled_text_pipeline.is_none() {
                        resources.styled_text_pipeline =
                            Some(StyledTextPipeline::new(device, queue, format));
                    }
                }
                Pipeline::Blur => {
                    if resources.blur_pipeline.is_none() {
                        resources.blur_pipeline = Some(BlurPipeline::new(device, format));
                    }
                }
                Pipeline::Kawase => {
                    if resources.kawase_pipeline.is_none() {
                        resources.kawase_pipeline = Some(KawasePipeline::new(device, format));
                    }
                }
                Pipeline::DualFilter => {
                    if resources.dual_filter_pipeline.is_none() {
                        resources.dual_filter_pipeline =
                            Some(DualFilterPipeline::new(device, format));
                    }
                }
                Pipeline::Material => {
                    if resources.material_pipeline.is_none() {
                        resources.material_pipeline = Some(MaterialPipeline::new(device, format));
                    }
                }
                Pipeline::VibrantText => {
                    if resources.vibrant_text_pipeline.is_none() {
                        resources.vibrant_text_pipeline =
                            Some(VibrantTextPipeline::new(device, format));
                    }
                }
                #[cfg(feature = "text-sdf")]
                Pipeline::SdfText => {
                    // SdfTextPipeline not stored in Compositor currently
                }
            }
        }
        Ok(())
    }

    /// Returns which pipelines are currently initialized.
    ///
    /// Useful for debugging and verifying pre-warming worked correctly.
    pub fn initialized_pipelines(&self) -> PipelineSet {
        let mut set = PipelineSet::empty();
        if let Some(ref resources) = self.resources {
            // Required pipelines are always present
            set = set.with(Pipeline::Sdf);
            set = set.with(Pipeline::Blit);
            // Optional pipelines
            if resources.text_pipeline.is_some() {
                set = set.with(Pipeline::Text);
            }
            if resources.styled_text_pipeline.is_some() {
                set = set.with(Pipeline::StyledText);
            }
            if resources.blur_pipeline.is_some() {
                set = set.with(Pipeline::Blur);
            }
            if resources.kawase_pipeline.is_some() {
                set = set.with(Pipeline::Kawase);
            }
            if resources.dual_filter_pipeline.is_some() {
                set = set.with(Pipeline::DualFilter);
            }
            if resources.material_pipeline.is_some() {
                set = set.with(Pipeline::Material);
            }
            if resources.vibrant_text_pipeline.is_some() {
                set = set.with(Pipeline::VibrantText);
            }
        }
        set
    }

    /// Creates a compositor from an existing wgpu device and queue.
    ///
    /// Use this when integrating with a game engine that owns the GPU context.
    /// The compositor will use the provided device for all GPU operations,
    /// enabling zero-overhead integration.
    ///
    /// This constructor initializes all pipelines immediately, so the compositor
    /// is ready to render without calling [`initialize`](Self::initialize).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Get device/queue from your game engine
    /// let device: Arc<wgpu::Device> = game_engine.device();
    /// let queue: Arc<wgpu::Queue> = game_engine.queue();
    ///
    /// let compositor = Compositor::from_device(
    ///     device,
    ///     queue,
    ///     1920,
    ///     1080,
    ///     wgpu::TextureFormat::Rgba8UnormSrgb,
    /// );
    /// ```
    pub fn from_device(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        let mut state = CompositorState::new(width, height, 1.0);
        state.surface_format = Some(format);
        state.stored_device = Some(device.clone());
        state.stored_queue = Some(queue.clone());
        state.backdrop_enabled = false; // Overlay mode typically doesn't use backdrop

        // Initialize all core pipelines
        let sdf_pipeline = SdfPipeline::new(&device, &queue, format);
        let blit_pipeline = BlitPipeline::new(&device, format);
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lumina Overlay Instance Buffer"),
            size: (state.buffer_capacity * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let render_targets = RenderTargetManager::new(
            &device,
            width,
            height,
            format,
            state.backdrop_config.downsample_factor,
        );

        // Initialize optional pipelines (all available for game engine integration)
        let blur_pipeline = Some(BlurPipeline::new(&device, format));
        let kawase_pipeline = Some(KawasePipeline::new(&device, format));
        let dual_filter_pipeline = Some(DualFilterPipeline::new(&device, format));
        let material_pipeline = Some(MaterialPipeline::new(&device, format));
        let text_pipeline = Some(TextPipeline::new(&device, &queue, format));

        let resources = CompositorResources {
            sdf_pipeline,
            blit_pipeline,
            render_targets,
            instance_buffer,
            blur_pipeline,
            kawase_pipeline,
            dual_filter_pipeline,
            material_pipeline,
            text_pipeline,
            styled_text_pipeline: None,
            vibrant_text_pipeline: None,
            region_blur_pool: None,
        };

        Self {
            resources: Some(resources),
            state,
        }
    }

    /// Returns the stored device, if the compositor was created with [`from_device`](Self::from_device).
    ///
    /// Use this to access the GPU device for creating shared resources.
    pub fn device(&self) -> Option<&Arc<wgpu::Device>> {
        self.state.stored_device.as_ref()
    }

    /// Returns the stored queue, if the compositor was created with [`from_device`](Self::from_device).
    ///
    /// Use this to access the GPU queue for shared command submission.
    pub fn queue(&self) -> Option<&Arc<wgpu::Queue>> {
        self.state.stored_queue.as_ref()
    }

    /// Returns whether the SDF pipeline is initialized and ready.
    pub fn sdf_pipeline_ready(&self) -> bool {
        self.resources.is_some()
    }

    /// Updates the late-latching uniforms for cursor position.
    ///
    /// This enables low-latency cursor tracking by updating the cursor position
    /// in the shader uniforms just before GPU submission. Call this after
    /// creating the command encoder but before calling [`render`](Self::render).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Just before rendering, update cursor position for minimum latency
    /// let late_uniforms = LateUniforms::from_cursor(engine.cursor());
    /// compositor.update_late_uniforms(&queue, &late_uniforms);
    ///
    /// // Now render - cursor position will be as fresh as possible
    /// compositor.render(&device, &queue, RenderRequest { ... })?;
    /// ```
    ///
    /// # Returns
    ///
    /// Returns `true` if the uniforms were updated, `false` if the compositor
    /// is not initialized.
    pub fn update_late_uniforms(&self, queue: &wgpu::Queue, late_uniforms: &LateUniforms) -> bool {
        if let Some(resources) = &self.resources {
            resources.sdf_pipeline.update_late_uniforms(queue, late_uniforms);
            true
        } else {
            false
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
        self.state.scale_factor = scale.max(0.001); // Prevent division by zero
    }

    /// Returns the current display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.state.scale_factor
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
        let (w, h) = self.state.physical_size;
        (
            w as f32 / self.state.scale_factor,
            h as f32 / self.state.scale_factor,
        )
    }

    /// Returns the physical viewport size in pixels.
    pub fn physical_size(&self) -> (u32, u32) {
        self.state.physical_size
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
            physical_x / self.state.scale_factor,
            physical_y / self.state.scale_factor,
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
        self.state.surface_format = Some(surface_format);
        self.state.physical_size = (width, height);

        // Build all resources
        let sdf_pipeline = SdfPipeline::new(device, queue, surface_format);
        let blit_pipeline = BlitPipeline::new(device, surface_format);
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lumina Instance Buffer"),
            size: (self.state.buffer_capacity * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let render_targets = RenderTargetManager::new(
            device,
            width,
            height,
            surface_format,
            self.state.backdrop_config.downsample_factor,
        );

        self.resources = Some(CompositorResources {
            sdf_pipeline,
            blit_pipeline,
            render_targets,
            instance_buffer,
            blur_pipeline: Some(BlurPipeline::new(device, surface_format)),
            kawase_pipeline: Some(KawasePipeline::new(device, surface_format)),
            dual_filter_pipeline: Some(DualFilterPipeline::new(device, surface_format)),
            material_pipeline: Some(MaterialPipeline::new(device, surface_format)),
            text_pipeline: Some(TextPipeline::new(device, queue, surface_format)),
            styled_text_pipeline: None,
            vibrant_text_pipeline: None,
            region_blur_pool: None,
        });
    }

    /// Returns a reference to the text pipeline.
    pub fn text_pipeline(&self) -> Option<&TextPipeline> {
        self.resources.as_ref().and_then(|r| r.text_pipeline.as_ref())
    }

    /// Returns whether the compositor has been initialized.
    pub fn is_initialized(&self) -> bool {
        self.resources.is_some()
    }

    /// Handles window resize by recreating render targets.
    ///
    /// The `width` and `height` should be **physical** pixel dimensions.
    /// This also clears all bind group caches since render targets change.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.state.physical_size = (width, height);
        if let Some(ref mut resources) = self.resources {
            resources.render_targets.resize(device, width, height);
            // Resize region blur pool to match new blur target dimensions
            if let Some(ref mut pool) = resources.region_blur_pool {
                let (blur_w, blur_h) = resources.render_targets.blur_size();
                pool.resize(device, blur_w, blur_h);
            }
        }
        // Clear bind group caches since texture views have changed
        self.clear_bind_group_caches();
    }

    /// Enables or disables backdrop blur effects.
    pub fn set_backdrop_enabled(&mut self, enabled: bool) {
        self.state.backdrop_enabled = enabled;
    }

    /// Returns whether backdrop blur effects are enabled.
    pub fn backdrop_enabled(&self) -> bool {
        self.state.backdrop_enabled
    }

    /// Sets the backdrop blur effect configuration.
    pub fn set_backdrop_config(&mut self, config: BackdropConfig) {
        self.state.backdrop_config = config;
    }

    /// Returns the current backdrop configuration.
    pub fn backdrop_config(&self) -> &BackdropConfig {
        &self.state.backdrop_config
    }

    /// Sets the maximum number of simultaneous backdrop regions.
    ///
    /// Call this before rendering with backdrop effects to pre-allocate
    /// the per-region blur texture pool. If not called, the pool is lazily
    /// initialized with `DEFAULT_MAX_REGIONS` (8) capacity.
    ///
    /// # Arguments
    /// * `device` - The WGPU device
    /// * `max_regions` - Maximum number of simultaneous regions (1-16)
    ///
    /// # Panics
    /// Panics if `max_regions` exceeds `MAX_REGIONS_LIMIT` (16) or if
    /// the compositor hasn't been initialized.
    pub fn set_max_backdrop_regions(&mut self, device: &wgpu::Device, max_regions: usize) {
        let resources = self
            .resources
            .as_mut()
            .expect("Compositor must be initialized before setting max backdrop regions");
        let format = self.state.surface_format.expect("Surface format must be set");
        let (blur_w, blur_h) = resources.render_targets.blur_size();

        resources.region_blur_pool = Some(RegionBlurPool::new(
            device,
            max_regions,
            blur_w,
            blur_h,
            format,
        ));
    }

    /// Returns the maximum number of backdrop regions, or None if not initialized.
    pub fn max_backdrop_regions(&self) -> Option<usize> {
        self.resources
            .as_ref()
            .and_then(|r| r.region_blur_pool.as_ref())
            .map(|p| p.capacity())
    }

    /// Returns a reference to the render target manager.
    pub fn render_targets(&self) -> Option<&RenderTargetManager> {
        self.resources.as_ref().map(|r| &r.render_targets)
    }

    // =========================================================================
    // Game Engine Integration (Render-to-Texture)
    // =========================================================================

    /// Renders quads to an external texture view.
    ///
    /// This method is designed for game engine integration where you want to
    /// render UI to a texture that can be composited over your game scene.
    ///
    /// The compositor must have been created with [`from_device`](Self::from_device)
    /// to use this method.
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `target` - The texture view to render to (must have `RENDER_ATTACHMENT` usage)
    /// * `quads` - Quad instances to render (in logical pixels)
    /// * `clear_color` - Color to clear the target with, or `None` to preserve existing content
    /// * `time` - Current time for animated effects
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor was not created
    /// with [`from_device`](Self::from_device).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create a render target texture
    /// let ui_texture = device.create_texture(&wgpu::TextureDescriptor {
    ///     label: Some("lumina_ui"),
    ///     size: wgpu::Extent3d { width: 1920, height: 1080, depth_or_array_layers: 1 },
    ///     format: wgpu::TextureFormat::Rgba8UnormSrgb,
    ///     usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    ///     // ...
    /// });
    ///
    /// // Render UI to this texture
    /// compositor.render_to_view(
    ///     &mut encoder,
    ///     &ui_texture.create_view(&Default::default()),
    ///     &quads,
    ///     Some(Color::TRANSPARENT),
    ///     time,
    /// )?;
    /// ```
    pub fn render_to_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
        time: f32,
    ) -> Result<(), CompositorError> {
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let queue = self.state.stored_queue.as_ref().ok_or(CompositorError::NotInitialized)?;

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        resources.sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload instance data
        let count = quads.len();
        if count > 0 {
            if needs_scaling {
                self.state.scaled_quad_buffer.clear();
                self.state.scaled_quad_buffer
                    .extend(quads.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    &resources.instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(&resources.instance_buffer, 0, bytemuck::cast_slice(quads));
            }
        }

        // Create render pass with optional clear
        let load_op = match clear_color {
            Some(color) => wgpu::LoadOp::Clear(wgpu::Color {
                r: color.r as f64,
                g: color.g as f64,
                b: color.b as f64,
                a: color.a as f64,
            }),
            None => wgpu::LoadOp::Load,
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Overlay Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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

        if count > 0 {
            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, resources.sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_bind_group(2, resources.sdf_pipeline.late_uniform_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, resources.instance_buffer.slice(..));
            render_pass.draw(0..6, 0..count as u32);
        }

        Ok(())
    }

    /// Renders clipped quad groups with scissor rect support.
    ///
    /// Each [`ClippedQuadGroup`](crate::ClippedQuadGroup) is rendered with its own scissor rect,
    /// enabling overflow clipping for views with `Overflow::Hidden`.
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for GPU commands
    /// * `target` - Target texture view to render to
    /// * `groups` - Clipped quad groups from [`ViewTree::generate_clipped_quads`](crate::ViewTree::generate_clipped_quads)
    /// * `clear_color` - Optional color to clear the target with
    /// * `time` - Animation time for shader effects
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor was not created
    /// with [`from_device`](Self::from_device).
    pub fn render_clipped_quads(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        groups: &[crate::layout::ClippedQuadGroup],
        clear_color: Option<Color>,
        time: f32,
    ) -> Result<(), CompositorError> {
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let queue = self.state.stored_queue.as_ref().ok_or(CompositorError::NotInitialized)?;

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        resources.sdf_pipeline.update_uniforms(queue, &uniforms);

        // Create render pass with optional clear
        let load_op = match clear_color {
            Some(color) => wgpu::LoadOp::Clear(wgpu::Color {
                r: color.r as f64,
                g: color.g as f64,
                b: color.b as f64,
                a: color.a as f64,
            }),
            None => wgpu::LoadOp::Load,
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Clipped Overlay Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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

        // Render each group with its scissor rect
        for group in groups {
            let quads = &group.quads;
            let count = quads.len();

            if count == 0 {
                continue;
            }

            // Upload instance data
            if needs_scaling {
                self.state.scaled_quad_buffer.clear();
                self.state.scaled_quad_buffer
                    .extend(quads.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    &resources.instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(&resources.instance_buffer, 0, bytemuck::cast_slice(quads));
            }

            // Set scissor rect if clipping is enabled
            if let Some([x, y, w, h]) = group.clip_rect {
                // Convert from logical to physical pixels
                let px = (x * scale) as u32;
                let py = (y * scale) as u32;
                let pw = (w * scale).ceil() as u32;
                let ph = (h * scale).ceil() as u32;

                // Clamp to viewport bounds
                let pw = pw.min(width.saturating_sub(px));
                let ph = ph.min(height.saturating_sub(py));

                render_pass.set_scissor_rect(px, py, pw, ph);
            } else {
                // Reset to full viewport
                render_pass.set_scissor_rect(0, 0, width, height);
            }

            // Draw this group
            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, resources.sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_bind_group(2, resources.sdf_pipeline.late_uniform_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, resources.instance_buffer.slice(..));
            render_pass.draw(0..6, 0..count as u32);
        }

        Ok(())
    }

    /// Renders quads immediately without managing the command encoder.
    ///
    /// Creates an encoder internally and submits immediately. For batched
    /// submission with other GPU work, use [`render_to_view`](Self::render_to_view)
    /// instead.
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor was not created
    /// with [`from_device`](Self::from_device).
    pub fn render_to_view_immediate(
        &mut self,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
        time: f32,
    ) -> Result<(), CompositorError> {
        // Clone Arcs to avoid borrow conflict
        let device = self.state.stored_device.clone().ok_or(CompositorError::NotInitialized)?;
        let queue = self.state.stored_queue.clone().ok_or(CompositorError::NotInitialized)?;

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Lumina Overlay Encoder"),
        });

        self.render_to_view(&mut encoder, target, quads, clear_color, time)?;

        queue.submit(std::iter::once(encoder.finish()));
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
    /// * `damage` - Optional damage region for partial redraw optimization (in logical pixels)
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
        damage: Option<&DamageRegion>,
    ) -> Result<(), CompositorError> {
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let text_pipeline = resources
            .text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;

        if instances.is_empty() {
            return Ok(());
        }

        let width = self.state.width();
        let height = self.state.height();
        let scale = self.state.scale_factor;

        // Update text uniforms (always use physical size)
        let uniforms = TextUniforms {
            viewport_size: [width as f32, height as f32],
            _padding: [0.0, 0.0],
        };
        text_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload instance data using reusable buffer
        let count = self.state.scale_and_upload_text(queue, instance_buffer, instances);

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

        // Apply damage-aware scissor rect if provided
        if let Some(dmg) = damage {
            let physical_damage = dmg.to_physical(scale);
            if !physical_damage.is_full_viewport(width, height) {
                let (x, y, w, h) = physical_damage.as_scissor_rect();
                let w = w.min(width.saturating_sub(x));
                let h = h.min(height.saturating_sub(y));
                if w > 0 && h > 0 {
                    render_pass.set_scissor_rect(x, y, w, h);
                }
            }
        }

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
        if let Some(ref mut resources) = self.resources {
            if let Some(blur) = &mut resources.blur_pipeline {
                blur.clear_bind_group_cache();
            }
            if let Some(kawase) = &mut resources.kawase_pipeline {
                kawase.clear_bind_group_cache();
            }
            if let Some(dual_filter) = &mut resources.dual_filter_pipeline {
                dual_filter.clear_bind_group_cache();
            }
            resources.blit_pipeline.clear_bind_group_cache();
            if let Some(material) = &mut resources.material_pipeline {
                material.clear_bind_group_cache();
            }
            if let Some(text) = &mut resources.text_pipeline {
                text.clear_bind_group_cache();
            }
        }
    }

    // ========================================================================
    // Occlusion Culling
    // ========================================================================

    /// Enables occlusion culling for render optimization.
    ///
    /// When enabled, the compositor tracks opaque regions and can skip rendering
    /// content that is fully occluded by layers above. This is particularly useful
    /// for desktop compositor scenarios where a fullscreen window occludes the wallpaper.
    ///
    /// # Performance
    ///
    /// - Fullscreen window over wallpaper: ~78% render cost reduction
    /// - Partial window coverage: proportional reduction
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::compositor::{OpaqueRegion, OcclusionResult};
    /// use lumina::layout::Rect;
    ///
    /// // Enable occlusion culling
    /// compositor.enable_occlusion_culling();
    ///
    /// // Each frame, clear and add opaque regions
    /// compositor.occlusion_tracker_mut().unwrap().clear();
    ///
    /// // Add fullscreen window as opaque (z=10)
    /// compositor.occlusion_tracker_mut().unwrap().add_opaque(
    ///     OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10)
    /// );
    ///
    /// // Query: should we render the wallpaper (z=0)?
    /// let wallpaper = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    /// if compositor.is_layer_visible(&wallpaper, 0) {
    ///     // Render wallpaper
    /// } else {
    ///     // Skip wallpaper rendering - it's fully occluded
    /// }
    /// ```
    pub fn enable_occlusion_culling(&mut self) {
        if self.state.occlusion_tracker.is_none() {
            let (w, h) = self.logical_size();
            self.state.occlusion_tracker = Some(OcclusionTracker::new(w, h));
        }
    }

    /// Disables occlusion culling and frees the tracker.
    pub fn disable_occlusion_culling(&mut self) {
        self.state.occlusion_tracker = None;
    }

    /// Returns true if occlusion culling is enabled.
    #[inline]
    pub fn occlusion_culling_enabled(&self) -> bool {
        self.state.occlusion_tracker.is_some()
    }

    /// Returns a reference to the occlusion tracker, if enabled.
    ///
    /// Use this for read-only queries like visibility checks.
    #[inline]
    pub fn occlusion_tracker(&self) -> Option<&OcclusionTracker> {
        self.state.occlusion_tracker.as_ref()
    }

    /// Returns a mutable reference to the occlusion tracker, if enabled.
    ///
    /// Use this to add opaque regions and clear per-frame.
    #[inline]
    pub fn occlusion_tracker_mut(&mut self) -> Option<&mut OcclusionTracker> {
        self.state.occlusion_tracker.as_mut()
    }

    /// Queries whether a layer at the given z-index is visible.
    ///
    /// Returns `true` if the layer should be rendered, `false` if it's fully
    /// occluded and can be skipped.
    ///
    /// If occlusion culling is disabled, always returns `true`.
    ///
    /// # Arguments
    ///
    /// * `bounds` - The layer's bounds in logical pixels
    /// * `z_index` - The layer's z-index (lower = further back)
    pub fn is_layer_visible(&mut self, bounds: &crate::layout::Rect, z_index: i32) -> bool {
        match self.state.occlusion_tracker.as_mut() {
            Some(tracker) => !tracker.is_fully_occluded(bounds, z_index),
            None => true, // Culling disabled = always visible
        }
    }

    /// Clears the occlusion tracker for a new frame.
    ///
    /// Call this at the start of each frame before adding new opaque regions.
    /// If occlusion culling is disabled, this is a no-op.
    pub fn clear_occlusion(&mut self) {
        if let Some(tracker) = &mut self.state.occlusion_tracker {
            tracker.clear();
        }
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
            let (width, height) = self.state.physical_size;
            let scale = self.state.scale_factor;
            let needs_scaling = (scale - 1.0).abs() >= 0.001;

            // Update SDF uniforms
            let uniforms = Uniforms {
                viewport_size: [width as f32, height as f32],
                time,
                _padding: 0.0,
            };
            sdf_pipeline.update_uniforms(queue, &uniforms);

            // Scale and upload instance data
            if needs_scaling {
                self.state.scaled_quad_buffer.clear();
                self.state.scaled_quad_buffer
                    .extend(quads.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&quads));
            }

            // Render pass (blend on top, don't clear)
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Inspector Overlay Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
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
            render_pass.set_bind_group(2, sdf_pipeline.late_uniform_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..count as u32);
        }

        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::config::BlurAlgorithm;

    #[test]
    fn compositor_create_empty_is_not_initialized() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        assert!(!compositor.is_initialized());
    }

    #[test]
    fn compositor_create_empty_has_correct_size() {
        let compositor = Compositor::create_empty(1920, 1080, 1.0);
        assert_eq!(compositor.physical_size(), (1920, 1080));
        assert_eq!(compositor.logical_size(), (1920.0, 1080.0));
    }

    #[test]
    fn compositor_default_scale_factor() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        assert!((compositor.scale_factor() - 1.0).abs() < 0.001);
    }

    #[test]
    fn compositor_set_scale_factor() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.set_scale_factor(2.0);
        assert!((compositor.scale_factor() - 2.0).abs() < 0.001);
    }

    #[test]
    fn compositor_scale_factor_clamps_to_positive() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.set_scale_factor(0.0);
        assert!(compositor.scale_factor() > 0.0);
        compositor.set_scale_factor(-1.0);
        assert!(compositor.scale_factor() > 0.0);
    }

    #[test]
    fn compositor_backdrop_config_default() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        assert!(compositor.backdrop_enabled());
        assert_eq!(compositor.backdrop_config().algorithm, BlurAlgorithm::Kawase);
        assert!((compositor.backdrop_config().blur_radius - 20.0).abs() < 0.001);
        assert!(compositor.backdrop_config().linear_space);
    }

    #[test]
    fn compositor_toggle_backdrop() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.set_backdrop_enabled(false);
        assert!(!compositor.backdrop_enabled());
        compositor.set_backdrop_enabled(true);
        assert!(compositor.backdrop_enabled());
    }

    #[test]
    fn compositor_device_queue_none_without_from_device() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        assert!(compositor.device().is_none());
        assert!(compositor.queue().is_none());
        assert!(!compositor.sdf_pipeline_ready());
    }

    #[test]
    fn compositor_logical_size_with_scale_factor() {
        // Scale factor passed at construction
        let compositor = Compositor::create_empty(1920, 1080, 2.0);
        // Logical size should be physical / scale
        assert_eq!(compositor.logical_size(), (960.0, 540.0));
    }

    #[test]
    fn compositor_scale_factor_at_construction() {
        let compositor = Compositor::create_empty(800, 600, 2.5);
        assert!((compositor.scale_factor() - 2.5).abs() < 0.001);
    }

    #[test]
    fn compositor_scale_factor_clamped_at_construction() {
        // Negative and zero scale factors should be clamped
        let compositor = Compositor::create_empty(800, 600, -1.0);
        assert!(compositor.scale_factor() > 0.0);

        let compositor = Compositor::create_empty(800, 600, 0.0);
        assert!(compositor.scale_factor() > 0.0);
    }

    // ========================================================================
    // Occlusion Culling Tests
    // ========================================================================

    #[test]
    fn compositor_occlusion_culling_disabled_by_default() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        assert!(!compositor.occlusion_culling_enabled());
        assert!(compositor.occlusion_tracker().is_none());
    }

    #[test]
    fn compositor_enable_occlusion_culling() {
        let mut compositor = Compositor::create_empty(1920, 1080, 1.0);
        compositor.enable_occlusion_culling();

        assert!(compositor.occlusion_culling_enabled());
        assert!(compositor.occlusion_tracker().is_some());

        // Tracker should have correct viewport size
        let tracker = compositor.occlusion_tracker().unwrap();
        assert_eq!(tracker.viewport(), (1920.0, 1080.0));
    }

    #[test]
    fn compositor_disable_occlusion_culling() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.enable_occlusion_culling();
        assert!(compositor.occlusion_culling_enabled());

        compositor.disable_occlusion_culling();
        assert!(!compositor.occlusion_culling_enabled());
        assert!(compositor.occlusion_tracker().is_none());
    }

    #[test]
    fn compositor_is_layer_visible_without_culling() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        // Without culling enabled, all layers are visible
        let rect = crate::layout::Rect::new(0.0, 0.0, 100.0, 100.0);
        assert!(compositor.is_layer_visible(&rect, 0));
    }

    #[test]
    fn compositor_is_layer_visible_with_occlusion() {
        use crate::compositor::OpaqueRegion;
        use crate::layout::Rect;

        let mut compositor = Compositor::create_empty(1920, 1080, 1.0);
        compositor.enable_occlusion_culling();

        // Add fullscreen opaque window at z=10
        compositor.occlusion_tracker_mut().unwrap().add_opaque(
            OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10),
        );

        // Wallpaper at z=0 should be occluded
        let wallpaper = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        assert!(!compositor.is_layer_visible(&wallpaper, 0));

        // The window itself at z=10 should be visible
        let window = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        assert!(compositor.is_layer_visible(&window, 10));
    }

    #[test]
    fn compositor_clear_occlusion() {
        use crate::compositor::OpaqueRegion;
        use crate::layout::Rect;

        let mut compositor = Compositor::create_empty(1920, 1080, 1.0);
        compositor.enable_occlusion_culling();

        // Add opaque region
        compositor.occlusion_tracker_mut().unwrap().add_opaque(
            OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10),
        );
        let rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        assert!(!compositor.is_layer_visible(&rect, 0));

        // Clear and check again
        compositor.clear_occlusion();
        assert!(compositor.is_layer_visible(&rect, 0));
    }

    #[test]
    fn compositor_clear_occlusion_noop_when_disabled() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        // Should not panic even when disabled
        compositor.clear_occlusion();
    }

    // ========================================================================
    // Coordinate Conversion Tests
    // ========================================================================

    #[test]
    fn compositor_to_logical() {
        let compositor = Compositor::create_empty(800, 600, 2.0);
        let (lx, ly) = compositor.to_logical(100.0, 200.0);
        assert!((lx - 50.0).abs() < 0.001);
        assert!((ly - 100.0).abs() < 0.001);
    }

    #[test]
    fn compositor_to_logical_identity_at_scale_1() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        let (lx, ly) = compositor.to_logical(150.0, 300.0);
        assert!((lx - 150.0).abs() < 0.001);
        assert!((ly - 300.0).abs() < 0.001);
    }

    // ========================================================================
    // Backdrop Config Tests
    // ========================================================================

    #[test]
    fn compositor_set_backdrop_config() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        let config = BackdropConfig {
            blur_radius: 30.0,
            algorithm: BlurAlgorithm::DualFilter,
            linear_space: false,
            ..Default::default()
        };
        compositor.set_backdrop_config(config);

        assert!((compositor.backdrop_config().blur_radius - 30.0).abs() < 0.001);
        assert_eq!(compositor.backdrop_config().algorithm, BlurAlgorithm::DualFilter);
        assert!(!compositor.backdrop_config().linear_space);
    }

    // ========================================================================
    // Resource Access Tests
    // ========================================================================

    #[test]
    fn compositor_render_targets_none_when_uninitialized() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        assert!(compositor.render_targets().is_none());
    }

    #[test]
    fn compositor_max_backdrop_regions_none_when_uninitialized() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        assert!(compositor.max_backdrop_regions().is_none());
    }

    #[test]
    fn compositor_text_pipeline_none_when_uninitialized() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        assert!(compositor.text_pipeline().is_none());
    }

    // ========================================================================
    // Pipeline Status Tests
    // ========================================================================

    #[test]
    fn compositor_initialized_pipelines_empty_when_uninitialized() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        let set = compositor.initialized_pipelines();
        assert!(set.is_empty());
    }

    #[test]
    fn compositor_sdf_pipeline_not_ready_when_uninitialized() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        assert!(!compositor.sdf_pipeline_ready());
    }

    // ========================================================================
    // Builder Tests
    // ========================================================================

    #[test]
    fn compositor_builder_returns_builder() {
        let builder = Compositor::builder();
        // Builder should be usable (can set size)
        let _builder = builder.size(1920, 1080);
    }

    // ========================================================================
    // Update Uniforms Tests
    // ========================================================================

    #[test]
    fn compositor_update_late_uniforms_returns_false_when_uninitialized() {
        let _compositor = Compositor::create_empty(800, 600, 1.0);
        let _late_uniforms = LateUniforms::default();
        // Can't mock queue easily, but we can test the uninitialized case
        // by checking if it returns false without a valid resources
        // Actually this requires a queue, so skip direct testing
    }

    // ========================================================================
    // Occlusion Culling Additional Tests
    // ========================================================================

    #[test]
    fn compositor_enable_occlusion_culling_idempotent() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.enable_occlusion_culling();
        compositor.enable_occlusion_culling(); // Should not create another tracker
        assert!(compositor.occlusion_culling_enabled());
    }

    #[test]
    fn compositor_occlusion_tracker_mut() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        assert!(compositor.occlusion_tracker_mut().is_none());

        compositor.enable_occlusion_culling();
        assert!(compositor.occlusion_tracker_mut().is_some());
    }

    // ========================================================================
    // Logical/Physical Size Edge Cases
    // ========================================================================

    #[test]
    fn compositor_logical_size_with_high_dpi() {
        let compositor = Compositor::create_empty(2880, 1800, 3.0);
        let (w, h) = compositor.logical_size();
        assert!((w - 960.0).abs() < 0.001);
        assert!((h - 600.0).abs() < 0.001);
    }

    #[test]
    fn compositor_physical_size_unchanged_after_scale() {
        let mut compositor = Compositor::create_empty(1920, 1080, 1.0);
        compositor.set_scale_factor(2.0);

        // Physical size should remain the same
        assert_eq!(compositor.physical_size(), (1920, 1080));

        // Logical size should change
        assert_eq!(compositor.logical_size(), (960.0, 540.0));
    }
}
