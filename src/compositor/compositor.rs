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
use crate::engine::DamageRegion;
use crate::backend::pipelines::{
    BlitCopyParams, BlitPipeline, BlurPassParams, BlurPipeline, DualFilterBlurParams,
    DualFilterPipeline, KawasePipeline, MaterialCompositeParams, MaterialPipeline, Pipeline,
    PipelineSet, SdfPipeline, StyledTextPipeline, TextPipeline, TextUniforms, Uniforms,
    VibrantTextPipeline,
};
use crate::compositor::builder::CompositorBuilder;
use crate::backend::render_targets::RenderTargetManager;
use crate::compositor::backdrop::BackdropRegion;
use crate::compositor::config::{BackdropConfig, BlurAlgorithm};
use crate::compositor::error::CompositorError;
use crate::compositor::occlusion::OcclusionTracker;
use crate::compositor::region_blur_pool::{ExpandedRect, RegionBlurPool, DEFAULT_MAX_REGIONS};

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
    /// Gaussian blur pipeline
    blur_pipeline: Option<BlurPipeline>,
    /// Kawase blur pipeline (faster alternative)
    kawase_pipeline: Option<KawasePipeline>,
    /// DualFilter blur pipeline (ultra-fast for large radii)
    dual_filter_pipeline: Option<DualFilterPipeline>,
    /// Blit/composite pipeline
    blit_pipeline: Option<BlitPipeline>,
    /// Material composite pipeline (vibrancy, brightness, noise)
    material_pipeline: Option<MaterialPipeline>,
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
    /// Stored device reference (for game engine integration)
    stored_device: Option<Arc<wgpu::Device>>,
    /// Stored queue reference (for game engine integration)
    stored_queue: Option<Arc<wgpu::Queue>>,
    /// SDF pipeline (for render_to_view)
    sdf_pipeline: Option<SdfPipeline>,
    /// Instance buffer (for render_to_view)
    instance_buffer: Option<wgpu::Buffer>,
    /// Per-region blur target pool for artifact-free multi-region rendering
    region_blur_pool: Option<RegionBlurPool>,
    /// Styled text pipeline (outlines and shadows)
    styled_text_pipeline: Option<StyledTextPipeline>,
    /// Vibrant text pipeline (backdrop-aware text)
    vibrant_text_pipeline: Option<VibrantTextPipeline>,
    /// Occlusion tracker for render culling optimization
    occlusion_tracker: Option<OcclusionTracker>,
}

/// Initial instance buffer capacity for render_to_view
const INITIAL_INSTANCE_CAPACITY: usize = 1024;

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
    fn create_empty(width: u32, height: u32, scale_factor: f32) -> Self {
        Self {
            render_targets: None,
            blur_pipeline: None,
            kawase_pipeline: None,
            dual_filter_pipeline: None,
            blit_pipeline: None,
            material_pipeline: None,
            text_pipeline: None,
            backdrop_config: BackdropConfig::default(),
            backdrop_enabled: true,
            surface_format: None,
            physical_size: (width, height),
            scale_factor: scale_factor.max(0.001),
            scaled_quad_buffer: Vec::new(),
            scaled_text_buffer: Vec::new(),
            stored_device: None,
            stored_queue: None,
            sdf_pipeline: None,
            instance_buffer: None,
            region_blur_pool: None,
            styled_text_pipeline: None,
            vibrant_text_pipeline: None,
            occlusion_tracker: None,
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
    ) -> Result<Self, CompositorError> {
        let mut compositor = Self {
            render_targets: None,
            blur_pipeline: None,
            kawase_pipeline: None,
            dual_filter_pipeline: None,
            blit_pipeline: None,
            material_pipeline: None,
            text_pipeline: None,
            backdrop_config: BackdropConfig::default(),
            backdrop_enabled: true,
            surface_format: Some(surface_format),
            physical_size: (width, height),
            scale_factor: scale_factor.max(0.001),
            scaled_quad_buffer: Vec::new(),
            scaled_text_buffer: Vec::new(),
            stored_device: None,
            stored_queue: None,
            sdf_pipeline: None,
            instance_buffer: None,
            region_blur_pool: None,
            styled_text_pipeline: None,
            vibrant_text_pipeline: None,
            occlusion_tracker: None,
        };

        // Pre-warm specified pipelines
        if let Some(set) = prewarm_set {
            compositor.prewarm_pipelines_internal(device, queue, surface_format, &set)?;
        }

        // Initialize render targets (needed for backdrop blur)
        compositor.render_targets = Some(RenderTargetManager::new(
            device,
            width,
            height,
            surface_format,
            compositor.backdrop_config.downsample_factor,
        ));

        Ok(compositor)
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
        let format = self.surface_format.ok_or(CompositorError::NotInitialized)?;
        self.prewarm_pipelines_internal(device, queue, format, &set)
    }

    /// Internal implementation of pipeline pre-warming.
    fn prewarm_pipelines_internal(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        set: &PipelineSet,
    ) -> Result<(), CompositorError> {
        for pipeline in set.iter() {
            match pipeline {
                Pipeline::Sdf => {
                    if self.sdf_pipeline.is_none() {
                        self.sdf_pipeline = Some(SdfPipeline::new(device, queue, format));
                        // Also create instance buffer
                        if self.instance_buffer.is_none() {
                            self.instance_buffer =
                                Some(device.create_buffer(&wgpu::BufferDescriptor {
                                    label: Some("Lumina Instance Buffer"),
                                    size: (INITIAL_INSTANCE_CAPACITY
                                        * std::mem::size_of::<QuadInstance>())
                                        as u64,
                                    usage: wgpu::BufferUsages::VERTEX
                                        | wgpu::BufferUsages::COPY_DST,
                                    mapped_at_creation: false,
                                }));
                        }
                    }
                }
                Pipeline::Text => {
                    if self.text_pipeline.is_none() {
                        self.text_pipeline = Some(TextPipeline::new(device, queue, format));
                    }
                }
                Pipeline::StyledText => {
                    if self.styled_text_pipeline.is_none() {
                        self.styled_text_pipeline =
                            Some(StyledTextPipeline::new(device, queue, format));
                    }
                }
                Pipeline::Blur => {
                    if self.blur_pipeline.is_none() {
                        self.blur_pipeline = Some(BlurPipeline::new(device, format));
                    }
                }
                Pipeline::Kawase => {
                    if self.kawase_pipeline.is_none() {
                        self.kawase_pipeline = Some(KawasePipeline::new(device, format));
                    }
                }
                Pipeline::DualFilter => {
                    if self.dual_filter_pipeline.is_none() {
                        self.dual_filter_pipeline = Some(DualFilterPipeline::new(device, format));
                    }
                }
                Pipeline::Material => {
                    if self.material_pipeline.is_none() {
                        self.material_pipeline = Some(MaterialPipeline::new(device, format));
                    }
                }
                Pipeline::VibrantText => {
                    if self.vibrant_text_pipeline.is_none() {
                        self.vibrant_text_pipeline = Some(VibrantTextPipeline::new(device, format));
                    }
                }
                Pipeline::Blit => {
                    if self.blit_pipeline.is_none() {
                        self.blit_pipeline = Some(BlitPipeline::new(device, format));
                    }
                }
                #[cfg(feature = "text-sdf")]
                Pipeline::SdfText => {
                    // SdfTextPipeline not stored in Compositor currently
                    // This would need a dedicated field if needed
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
        if self.sdf_pipeline.is_some() {
            set = set.with(Pipeline::Sdf);
        }
        if self.text_pipeline.is_some() {
            set = set.with(Pipeline::Text);
        }
        if self.styled_text_pipeline.is_some() {
            set = set.with(Pipeline::StyledText);
        }
        if self.blur_pipeline.is_some() {
            set = set.with(Pipeline::Blur);
        }
        if self.kawase_pipeline.is_some() {
            set = set.with(Pipeline::Kawase);
        }
        if self.dual_filter_pipeline.is_some() {
            set = set.with(Pipeline::DualFilter);
        }
        if self.material_pipeline.is_some() {
            set = set.with(Pipeline::Material);
        }
        if self.vibrant_text_pipeline.is_some() {
            set = set.with(Pipeline::VibrantText);
        }
        if self.blit_pipeline.is_some() {
            set = set.with(Pipeline::Blit);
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
        // Initialize SDF pipeline
        let sdf_pipeline = SdfPipeline::new(&device, &queue, format);

        // Initialize instance buffer
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lumina Overlay Instance Buffer"),
            size: (INITIAL_INSTANCE_CAPACITY * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Initialize other pipelines
        let blur_pipeline = BlurPipeline::new(&device, format);
        let kawase_pipeline = KawasePipeline::new(&device, format);
        let dual_filter_pipeline = DualFilterPipeline::new(&device, format);
        let blit_pipeline = BlitPipeline::new(&device, format);
        let material_pipeline = MaterialPipeline::new(&device, format);
        let text_pipeline = TextPipeline::new(&device, &queue, format);
        let backdrop_config = BackdropConfig::default();

        let render_targets = RenderTargetManager::new(
            &device,
            width,
            height,
            format,
            backdrop_config.downsample_factor,
        );

        Self {
            render_targets: Some(render_targets),
            blur_pipeline: Some(blur_pipeline),
            kawase_pipeline: Some(kawase_pipeline),
            dual_filter_pipeline: Some(dual_filter_pipeline),
            blit_pipeline: Some(blit_pipeline),
            material_pipeline: Some(material_pipeline),
            text_pipeline: Some(text_pipeline),
            backdrop_config,
            backdrop_enabled: false, // Overlay mode typically doesn't use backdrop
            surface_format: Some(format),
            physical_size: (width, height),
            scale_factor: 1.0,
            scaled_quad_buffer: Vec::new(),
            scaled_text_buffer: Vec::new(),
            stored_device: Some(device),
            stored_queue: Some(queue),
            sdf_pipeline: Some(sdf_pipeline),
            instance_buffer: Some(instance_buffer),
            region_blur_pool: None,
            styled_text_pipeline: None,
            vibrant_text_pipeline: None,
            occlusion_tracker: None,
        }
    }

    /// Returns the stored device, if the compositor was created with [`from_device`](Self::from_device).
    ///
    /// Use this to access the GPU device for creating shared resources.
    pub fn device(&self) -> Option<&Arc<wgpu::Device>> {
        self.stored_device.as_ref()
    }

    /// Returns the stored queue, if the compositor was created with [`from_device`](Self::from_device).
    ///
    /// Use this to access the GPU queue for shared command submission.
    pub fn queue(&self) -> Option<&Arc<wgpu::Queue>> {
        self.stored_queue.as_ref()
    }

    /// Returns whether the SDF pipeline is initialized and ready.
    pub fn sdf_pipeline_ready(&self) -> bool {
        self.sdf_pipeline.is_some()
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
        self.kawase_pipeline = Some(KawasePipeline::new(device, surface_format));
        self.dual_filter_pipeline = Some(DualFilterPipeline::new(device, surface_format));
        self.blit_pipeline = Some(BlitPipeline::new(device, surface_format));
        self.material_pipeline = Some(MaterialPipeline::new(device, surface_format));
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
            // Resize region blur pool to match new blur target dimensions
            if let Some(ref mut pool) = self.region_blur_pool {
                let (blur_w, blur_h) = targets.blur_size();
                pool.resize(device, blur_w, blur_h);
            }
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

    /// Sets the maximum number of simultaneous backdrop regions.
    ///
    /// Call this before `render_with_backdrop_regions()` to pre-allocate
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
        let targets = self
            .render_targets
            .as_ref()
            .expect("Compositor must be initialized before setting max backdrop regions");
        let format = self.surface_format.expect("Surface format must be set");
        let (blur_w, blur_h) = targets.blur_size();

        self.region_blur_pool = Some(RegionBlurPool::new(
            device,
            max_regions,
            blur_w,
            blur_h,
            format,
        ));
    }

    /// Returns the maximum number of backdrop regions, or None if not initialized.
    pub fn max_backdrop_regions(&self) -> Option<usize> {
        self.region_blur_pool.as_ref().map(|p| p.capacity())
    }

    /// Returns a reference to the render target manager.
    pub fn render_targets(&self) -> Option<&RenderTargetManager> {
        self.render_targets.as_ref()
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
        let sdf_pipeline = self
            .sdf_pipeline
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let instance_buffer = self
            .instance_buffer
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self
            .stored_queue
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let (width, height) = self.physical_size;
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload instance data
        let count = quads.len();
        if count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer
                    .extend(quads.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(quads));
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
            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_bind_group(2, sdf_pipeline.late_uniform_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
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
        let sdf_pipeline = self
            .sdf_pipeline
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let instance_buffer = self
            .instance_buffer
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self
            .stored_queue
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let (width, height) = self.physical_size;
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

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
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer
                    .extend(quads.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(quads));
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
            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_bind_group(2, sdf_pipeline.late_uniform_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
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
        let device = self
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Lumina Overlay Encoder"),
        });

        self.render_to_view(&mut encoder, target, quads, clear_color, time)?;

        queue.submit(std::iter::once(encoder.finish()));
        Ok(())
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
    /// * `damage` - Optional damage region for partial redraw optimization (in logical pixels)
    ///
    /// # Damage-Aware Backdrop Rendering
    ///
    /// When a `damage` region is provided, scissor rects are applied to the background
    /// rendering (Pass 1) and foreground rendering (Pass 6) passes. The blur passes
    /// themselves run on the full texture because the blur kernel needs neighboring
    /// pixels for correct results.
    ///
    /// For optimal performance with damage tracking, consider that small damage regions
    /// still require a full blur pass. Damage-aware rendering is most beneficial when
    /// the damage region is a significant portion of the screen but not the entire
    /// viewport, reducing pixel shader work in the SDF rendering passes.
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
        damage: Option<&DamageRegion>,
    ) -> Result<(), CompositorError> {
        // Accessibility: reduced transparency mode uses solid color instead of blur
        if self.backdrop_config.reduced_transparency {
            return self.render_with_solid_backdrop(
                encoder,
                queue,
                output_view,
                sdf_pipeline,
                instance_buffer,
                background_instances,
                foreground_instances,
                self.backdrop_config.solid_fallback_color,
                time,
            );
        }

        let targets = self
            .render_targets
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let blit_pipeline = self
            .blit_pipeline
            .as_ref()
            .ok_or(CompositorError::pipeline_not_ready(Pipeline::Blit))?;

        let (width, height) = targets.size();
        let (blur_width, blur_height) = targets.blur_size();
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Compute physical scissor rect from damage region if provided
        let scissor_rect: Option<(u32, u32, u32, u32)> = damage.and_then(|dmg| {
            let physical_damage = dmg.to_physical(scale);
            if physical_damage.is_full_viewport(width, height) {
                None // Full viewport - skip scissor for efficiency
            } else {
                let (x, y, w, h) = physical_damage.as_scissor_rect();
                let w = w.min(width.saturating_sub(x));
                let h = h.min(height.saturating_sub(y));
                if w > 0 && h > 0 {
                    Some((x, y, w, h))
                } else {
                    None
                }
            }
        });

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
                self.scaled_quad_buffer
                    .extend(background_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(background_instances),
                );
            }
        }

        // Store view refs for use after borrow ends
        let scene_view = &targets.scene.view;
        let blur_a_view = &targets.blur_a.view;
        let blur_b_view = &targets.blur_b.view;

        // Pass 1: Render background to scene target
        // Note: We don't apply scissor here because the scene texture feeds the blur,
        // and the blur kernel needs neighboring pixels. The scene needs full content.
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
                render_pass.set_bind_group(2, sdf_pipeline.late_uniform_bind_group(), &[]);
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
                scissor_rect: None,
                source_rect: None,
                corner_radii: [0.0; 4],
            },
        );

        // Pass 3 & 4: Blur passes - algorithm selection
        let blur_result_in_a = match self.backdrop_config.algorithm {
            BlurAlgorithm::Gaussian => {
                // Classic Gaussian blur: horizontal + vertical passes
                let blur_pipeline = self
                    .blur_pipeline
                    .as_ref()
                    .ok_or(CompositorError::pipeline_not_ready(Pipeline::Blur))?;

                // Use blur_radius as sigma for Gaussian
                let sigma = self.backdrop_config.blur_radius;

                // Horizontal blur (blur_a -> blur_b)
                blur_pipeline.encode_horizontal_pass(
                    encoder,
                    queue,
                    device,
                    &BlurPassParams {
                        source: blur_a_view,
                        target: blur_b_view,
                        width: blur_width,
                        height: blur_height,
                        sigma,
                    },
                );

                // Vertical blur (blur_b -> blur_a)
                blur_pipeline.encode_vertical_pass(
                    encoder,
                    queue,
                    device,
                    &BlurPassParams {
                        source: blur_b_view,
                        target: blur_a_view,
                        width: blur_width,
                        height: blur_height,
                        sigma,
                    },
                );

                true // Result is in blur_a
            }
            BlurAlgorithm::Kawase => {
                // Kawase blur: iterative box filtering (~7× faster)
                let kawase_pipeline = self
                    .kawase_pipeline
                    .as_ref()
                    .ok_or(CompositorError::pipeline_not_ready(Pipeline::Kawase))?;

                // Convert blur_radius to iteration count for visual equivalence
                let iterations =
                    KawasePipeline::radius_to_iterations(self.backdrop_config.blur_radius);

                kawase_pipeline.encode_blur(
                    encoder,
                    queue,
                    device,
                    blur_a_view,
                    blur_b_view,
                    blur_width,
                    blur_height,
                    iterations,
                    self.backdrop_config.linear_space,
                )
            }
            BlurAlgorithm::DualFilter => {
                // DualFilter blur: pyramid downsample/upsample (~14× faster than Gaussian)
                let dual_filter_pipeline = self
                    .dual_filter_pipeline
                    .as_mut()
                    .ok_or(CompositorError::pipeline_not_ready(Pipeline::DualFilter))?;

                // Convert blur_radius to mip level count for visual equivalence
                let levels = DualFilterPipeline::radius_to_levels(self.backdrop_config.blur_radius);

                dual_filter_pipeline.encode_blur(
                    encoder,
                    queue,
                    device,
                    &DualFilterBlurParams {
                        source: blur_a_view,
                        target: blur_b_view,
                        width: blur_width,
                        height: blur_height,
                        levels,
                        linear_space: self.backdrop_config.linear_space,
                    },
                );
                // DualFilter writes to target (blur_b), so result is NOT in blur_a
                false
            }
        };

        // Select the texture containing the blur result
        let blur_result_view = if blur_result_in_a {
            blur_a_view
        } else {
            blur_b_view
        };

        // Pass 5: Composite blurred result to output with material effects
        // Use material pipeline if vibrancy/brightness/noise are active, otherwise use simple blit
        let has_material_effects = (self.backdrop_config.vibrancy - 1.0).abs() > 0.001
            || self.backdrop_config.brightness.abs() > 0.001
            || self.backdrop_config.noise_intensity > 0.001;

        if has_material_effects {
            let material_pipeline = self
                .material_pipeline
                .as_ref()
                .ok_or(CompositorError::pipeline_not_ready(Pipeline::Material))?;

            material_pipeline.encode_composite(
                encoder,
                queue,
                device,
                &MaterialCompositeParams {
                    source: blur_result_view,
                    target: output_view,
                    tint: self.backdrop_config.tint.into(),
                    clear: true,
                    vibrancy: self.backdrop_config.vibrancy,
                    brightness: self.backdrop_config.brightness,
                    noise_intensity: self.backdrop_config.noise_intensity,
                    linear_space: self.backdrop_config.linear_space,
                    stable_noise: self.backdrop_config.noise_stable,
                    time,
                    scissor_rect: None,
                    corner_radii: [0.0; 4],
                },
            );
        } else {
            // Simple copy with tint (no material effects)
            blit_pipeline.encode_copy(
                encoder,
                queue,
                device,
                &BlitCopyParams {
                    source: blur_result_view,
                    target: output_view,
                    tint: self.backdrop_config.tint.into(),
                    clear: true,
                    scissor_rect: None,
                    source_rect: None,
                    corner_radii: [0.0; 4],
                },
            );
        }

        // Pass 6: Render foreground on top
        // Foreground can use scissor rect since it doesn't feed any blur passes
        let fg_count = foreground_instances.len();
        if fg_count > 0 {
            // Scale and upload foreground instance data using reusable buffer
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer
                    .extend(foreground_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(foreground_instances),
                );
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

            // Apply damage-aware scissor rect to foreground rendering
            if let Some((x, y, w, h)) = scissor_rect {
                render_pass.set_scissor_rect(x, y, w, h);
            }

            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_bind_group(2, sdf_pipeline.late_uniform_bind_group(), &[]);
            render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
            render_pass.draw(0..6, 0..fg_count as u32);
        }

        Ok(())
    }

    /// Renders with a solid color backdrop (reduced transparency fallback).
    ///
    /// This is used when `reduced_transparency` mode is enabled for accessibility.
    /// Instead of blur effects, renders the background content behind a solid
    /// color overlay.
    #[allow(clippy::too_many_arguments)]
    fn render_with_solid_backdrop(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        background_instances: &[QuadInstance],
        foreground_instances: &[QuadInstance],
        solid_color: Color,
        time: f32,
    ) -> Result<(), CompositorError> {
        let (width, height) = self.physical_size;
        if width == 0 || height == 0 {
            return Err(CompositorError::ZeroSize);
        }

        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Convert solid color to wgpu::Color
        let solid_wgpu_color = wgpu::Color {
            r: solid_color.r as f64,
            g: solid_color.g as f64,
            b: solid_color.b as f64,
            a: solid_color.a as f64,
        };

        // Pass 1: Clear to solid color (this replaces the blur effect)
        {
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Solid Backdrop Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(solid_wgpu_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        }

        // Optionally render background instances with reduced alpha
        // This gives a subtle hint of the content behind without transparency effects
        let bg_count = background_instances.len();
        if bg_count > 0 {
            // Scale instances
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer
                    .extend(background_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(background_instances),
                );
            }

            // Render background with very low opacity as a subtle hint
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Background Hint Pass"),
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
            // Note: We render the background but it's already behind the solid color
            // In a full implementation, we might apply a very low alpha multiply
            render_pass.draw(0..6, 0..bg_count as u32);
        }

        // Pass 2: Render foreground on top
        let fg_count = foreground_instances.len();
        if fg_count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer
                    .extend(foreground_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(foreground_instances),
                );
            }

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Foreground Pass (Solid Backdrop)"),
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
            render_pass.draw(0..6, 0..fg_count as u32);
        }

        Ok(())
    }

    /// Renders with per-element backdrop blur regions.
    ///
    /// This is the advanced rendering method that supports multiple backdrop regions,
    /// each with their own configuration. Use this for sidebars, cards, modals, etc.
    /// that each need their own backdrop blur effect.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `device` - WGPU device
    /// * `queue` - WGPU queue
    /// * `output_view` - The final render target
    /// * `sdf_pipeline` - The SDF pipeline for rendering shapes
    /// * `instance_buffer` - Buffer containing quad instances
    /// * `background_instances` - Instances to render as background (will be blurred)
    /// * `regions` - Per-element backdrop regions with their configurations
    /// * `foreground_instances` - Instances to render on top (won't be blurred)
    /// * `clear_color` - Background clear color
    /// * `time` - Current time for animated effects
    /// * `damage` - Optional damage region for partial redraw optimization
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_backdrop_regions(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        background_instances: &[QuadInstance],
        regions: &[BackdropRegion],
        foreground_instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f32,
        damage: Option<&DamageRegion>,
    ) -> Result<(), CompositorError> {
        // Fast path: no backdrop effects needed, use simple single-pass render
        if regions.is_empty() && foreground_instances.is_empty() {
            return self.render(
                encoder,
                queue,
                output_view,
                sdf_pipeline,
                instance_buffer,
                background_instances,
                clear_color,
                time,
                damage,
                None, // texture_bind_group
            );
        }

        // If we have foreground but no per-region blur, use full-screen backdrop
        if regions.is_empty() {
            return self.render_with_backdrop(
                encoder,
                device,
                queue,
                output_view,
                sdf_pipeline,
                instance_buffer,
                background_instances,
                foreground_instances,
                clear_color,
                time,
                damage,
            );
        }

        let targets = self
            .render_targets
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let blit_pipeline = self
            .blit_pipeline
            .as_ref()
            .ok_or(CompositorError::pipeline_not_ready(Pipeline::Blit))?;

        let (width, height) = targets.size();
        let (blur_width, blur_height) = targets.blur_size();
        let scale = self.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Update SDF uniforms
        let uniforms = Uniforms {
            viewport_size: [width as f32, height as f32],
            time,
            _padding: 0.0,
        };
        sdf_pipeline.update_uniforms(queue, &uniforms);

        // Scale and upload background instance data
        let bg_count = background_instances.len();
        if bg_count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer
                    .extend(background_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(background_instances),
                );
            }
        }

        let scene_view = &targets.scene.view;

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
                render_pass.set_bind_group(2, sdf_pipeline.late_uniform_bind_group(), &[]);
                render_pass.set_vertex_buffer(0, sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
                render_pass.draw(0..6, 0..bg_count as u32);
            }
        }

        // Lazy-initialize region blur pool if needed
        let format = self
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        if self.region_blur_pool.is_none() {
            self.region_blur_pool = Some(RegionBlurPool::new(
                device,
                DEFAULT_MAX_REGIONS,
                blur_width,
                blur_height,
                format,
            ));
        }

        // Get pool reference (we know it exists now)
        let pool = self.region_blur_pool.as_ref().unwrap();

        // Validate we have capacity
        if !pool.has_capacity_for(regions.len()) {
            return Err(CompositorError::TooManyBackdropRegions {
                requested: regions.len(),
                capacity: pool.capacity(),
            });
        }

        // Calculate viewport size in logical pixels for ExpandedRect calculations
        let logical_width = width as f32 / scale;
        let logical_height = height as f32 / scale;

        // Clear the output with the background color first
        {
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Clear Output"),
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
        }

        // Phase 1: Blit each region's expanded area to its dedicated blur target
        let mut expanded_rects = Vec::with_capacity(regions.len());
        for (i, region) in regions.iter().enumerate() {
            let config = &region.config;

            // Calculate expanded rect with padding for clean blur edges
            // Note: All values are in logical pixels - the blur_radius stays in logical
            // space to match the rect and viewport dimensions
            let expanded = ExpandedRect::new(
                region.rect,
                config.blur_radius,
                (logical_width, logical_height),
            );
            expanded_rects.push(expanded);

            // Source UV rect: sample just this region from the scene texture
            // Note: expanded is in logical pixels, so we divide by logical dimensions
            let source_uv = expanded.source_uv_rect((logical_width, logical_height));

            // Blit scene[expanded_rect] → pool.blur_a[i]
            // Use encode_copy_isolated to avoid uniform buffer race condition
            blit_pipeline.encode_copy_isolated(
                encoder,
                queue,
                device,
                &BlitCopyParams {
                    source: scene_view,
                    target: pool.blur_a_view(i),
                    tint: [1.0, 1.0, 1.0, 1.0],
                    clear: true,
                    scissor_rect: None,
                    source_rect: Some(source_uv),
                    corner_radii: [0.0; 4],
                },
            );
        }

        // Phase 2: Blur each region's target
        // Store which buffer contains the result for each region
        let mut blur_results_in_a = Vec::with_capacity(regions.len());
        for (i, region) in regions.iter().enumerate() {
            let config = &region.config;
            let blur_a = pool.blur_a_view(i);
            let blur_b = pool.blur_b_view(i);

            let result_in_a = match config.algorithm {
                BlurAlgorithm::Gaussian => {
                    let blur_pipeline = self
                        .blur_pipeline
                        .as_ref()
                        .ok_or(CompositorError::pipeline_not_ready(Pipeline::Blur))?;
                    let sigma = config.blur_radius;

                    blur_pipeline.encode_horizontal_pass(
                        encoder,
                        queue,
                        device,
                        &BlurPassParams {
                            source: blur_a,
                            target: blur_b,
                            width: blur_width,
                            height: blur_height,
                            sigma,
                        },
                    );
                    blur_pipeline.encode_vertical_pass(
                        encoder,
                        queue,
                        device,
                        &BlurPassParams {
                            source: blur_b,
                            target: blur_a,
                            width: blur_width,
                            height: blur_height,
                            sigma,
                        },
                    );
                    true
                }
                BlurAlgorithm::Kawase | BlurAlgorithm::DualFilter => {
                    let kawase_pipeline = self
                        .kawase_pipeline
                        .as_ref()
                        .ok_or(CompositorError::pipeline_not_ready(Pipeline::Kawase))?;
                    let iterations = KawasePipeline::radius_to_iterations(config.blur_radius);

                    // Use encode_blur_isolated to avoid uniform buffer race condition
                    // when multiple regions are blurred in the same command encoder
                    kawase_pipeline.encode_blur_isolated(
                        encoder,
                        device,
                        blur_a,
                        blur_b,
                        blur_width,
                        blur_height,
                        iterations,
                        config.linear_space,
                    )
                }
            };
            blur_results_in_a.push(result_in_a);
        }

        // Phase 3: Composite each region to the output
        for (i, region) in regions.iter().enumerate() {
            let config = &region.config;
            let expanded = &expanded_rects[i];
            let blur_result_view = if blur_results_in_a[i] {
                pool.blur_a_view(i)
            } else {
                pool.blur_b_view(i)
            };

            let (rx, ry, rw, rh) = region.bounds();

            // Scale original rect to physical pixels for scissor
            let physical_rect_f = [rx * scale, ry * scale, rw * scale, rh * scale];
            let physical_rect = [
                physical_rect_f[0] as u32,
                physical_rect_f[1] as u32,
                physical_rect_f[2].ceil() as u32,
                physical_rect_f[3].ceil() as u32,
            ];

            // Calculate adjusted source_rect that compensates for scissor position
            // This ensures the scissor region maps correctly to the composite UV rect
            let adjusted_source_rect = expanded
                .adjusted_source_rect_for_scissor(physical_rect_f, (width as f32, height as f32));

            // Scale corner radii to physical pixels
            let physical_corner_radii = [
                region.corner_radii[0] * scale,
                region.corner_radii[1] * scale,
                region.corner_radii[2] * scale,
                region.corner_radii[3] * scale,
            ];

            // Composite to output with scissor rect
            let has_material_effects = (config.vibrancy - 1.0).abs() > 0.001
                || config.brightness.abs() > 0.001
                || config.noise_intensity > 0.001;

            if has_material_effects {
                let material_pipeline = self
                    .material_pipeline
                    .as_ref()
                    .ok_or(CompositorError::pipeline_not_ready(Pipeline::Material))?;

                material_pipeline.encode_composite_with_source_rect(
                    encoder,
                    queue,
                    device,
                    &MaterialCompositeParams {
                        source: blur_result_view,
                        target: output_view,
                        tint: config.tint.into(),
                        clear: false,
                        vibrancy: config.vibrancy,
                        brightness: config.brightness,
                        noise_intensity: config.noise_intensity,
                        linear_space: config.linear_space,
                        stable_noise: config.noise_stable,
                        time,
                        scissor_rect: Some(physical_rect),
                        corner_radii: physical_corner_radii,
                    },
                    adjusted_source_rect,
                );
            } else {
                // Simple blit with scissor rect and adjusted source_rect UV mapping
                // Use encode_copy_isolated to avoid uniform buffer race condition
                // when multiple regions are composited in the same command encoder
                blit_pipeline.encode_copy_isolated(
                    encoder,
                    queue,
                    device,
                    &BlitCopyParams {
                        source: blur_result_view,
                        target: output_view,
                        tint: config.tint.into(),
                        clear: false,
                        scissor_rect: Some(physical_rect),
                        source_rect: Some(adjusted_source_rect),
                        corner_radii: physical_corner_radii,
                    },
                );
            }
        }

        // Pass N: Render foreground on top
        let fg_count = foreground_instances.len();
        if fg_count > 0 {
            if needs_scaling {
                self.scaled_quad_buffer.clear();
                self.scaled_quad_buffer
                    .extend(foreground_instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.scaled_quad_buffer),
                );
            } else {
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(foreground_instances),
                );
            }

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene Pass (Foreground)"),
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

            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, sdf_pipeline.dummy_texture_bind_group(), &[]);
            render_pass.set_bind_group(2, sdf_pipeline.late_uniform_bind_group(), &[]);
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
    /// * `damage` - Optional damage region for partial redraw optimization (in logical pixels)
    /// * `texture_bind_group` - Optional custom texture bind group from [`TextureManager`]
    ///
    /// # Damage-Aware Rendering
    ///
    /// When a `damage` region is provided, the compositor sets a GPU scissor rect
    /// to limit pixel shader work to only the damaged area. This can significantly
    /// reduce GPU load when only a small portion of the screen needs updating
    /// (e.g., a blinking cursor, a single animating element).
    ///
    /// The damage region should be in **logical pixels** and will be automatically
    /// scaled to physical pixels. If the damage covers the full viewport, scissor
    /// testing is skipped for efficiency.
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
        damage: Option<&DamageRegion>,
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
                self.scaled_quad_buffer
                    .extend(instances.iter().map(|i| i.scaled(scale)));
                queue.write_buffer(
                    instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.scaled_quad_buffer),
                );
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

        // Apply damage-aware scissor rect if provided
        if let Some(dmg) = damage {
            // Convert logical damage to physical pixels
            let physical_damage = dmg.to_physical(scale);
            // Only set scissor if damage doesn't cover full viewport
            if !physical_damage.is_full_viewport(width, height) {
                let (x, y, w, h) = physical_damage.as_scissor_rect();
                // Clamp to viewport bounds
                let w = w.min(width.saturating_sub(x));
                let h = h.min(height.saturating_sub(y));
                if w > 0 && h > 0 {
                    render_pass.set_scissor_rect(x, y, w, h);
                }
            }
        }

        if count > 0 {
            let tex_bind_group =
                texture_bind_group.unwrap_or_else(|| sdf_pipeline.dummy_texture_bind_group());
            render_pass.set_pipeline(sdf_pipeline.pipeline());
            render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
            render_pass.set_bind_group(1, tex_bind_group, &[]);
            render_pass.set_bind_group(2, sdf_pipeline.late_uniform_bind_group(), &[]);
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
    /// * `damage` - Optional damage region for partial redraw optimization (in logical pixels)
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
        damage: Option<&DamageRegion>,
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
            self.scaled_quad_buffer
                .extend(instances.iter().map(|i| i.scaled(scale)));
            queue.write_buffer(
                instance_buffer,
                0,
                bytemuck::cast_slice(&self.scaled_quad_buffer),
            );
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

        let tex_bind_group =
            texture_bind_group.unwrap_or_else(|| sdf_pipeline.dummy_texture_bind_group());
        render_pass.set_pipeline(sdf_pipeline.pipeline());
        render_pass.set_bind_group(0, sdf_pipeline.uniform_bind_group(), &[]);
        render_pass.set_bind_group(1, tex_bind_group, &[]);
        render_pass.set_bind_group(2, sdf_pipeline.late_uniform_bind_group(), &[]);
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
        let text_pipeline = self
            .text_pipeline
            .as_ref()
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
            self.scaled_text_buffer
                .extend(instances.iter().map(|i| i.scaled(scale)));
            queue.write_buffer(
                instance_buffer,
                0,
                bytemuck::cast_slice(&self.scaled_text_buffer),
            );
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
        if let Some(blur) = &mut self.blur_pipeline {
            blur.clear_bind_group_cache();
        }
        if let Some(kawase) = &mut self.kawase_pipeline {
            kawase.clear_bind_group_cache();
        }
        if let Some(dual_filter) = &mut self.dual_filter_pipeline {
            dual_filter.clear_bind_group_cache();
        }
        if let Some(blit) = &mut self.blit_pipeline {
            blit.clear_bind_group_cache();
        }
        if let Some(material) = &mut self.material_pipeline {
            material.clear_bind_group_cache();
        }
        if let Some(text) = &mut self.text_pipeline {
            text.clear_bind_group_cache();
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
        if self.occlusion_tracker.is_none() {
            let (w, h) = self.logical_size();
            self.occlusion_tracker = Some(OcclusionTracker::new(w, h));
        }
    }

    /// Disables occlusion culling and frees the tracker.
    pub fn disable_occlusion_culling(&mut self) {
        self.occlusion_tracker = None;
    }

    /// Returns true if occlusion culling is enabled.
    #[inline]
    pub fn occlusion_culling_enabled(&self) -> bool {
        self.occlusion_tracker.is_some()
    }

    /// Returns a reference to the occlusion tracker, if enabled.
    ///
    /// Use this for read-only queries like visibility checks.
    #[inline]
    pub fn occlusion_tracker(&self) -> Option<&OcclusionTracker> {
        self.occlusion_tracker.as_ref()
    }

    /// Returns a mutable reference to the occlusion tracker, if enabled.
    ///
    /// Use this to add opaque regions and clear per-frame.
    #[inline]
    pub fn occlusion_tracker_mut(&mut self) -> Option<&mut OcclusionTracker> {
        self.occlusion_tracker.as_mut()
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
        match self.occlusion_tracker.as_mut() {
            Some(tracker) => !tracker.is_fully_occluded(bounds, z_index),
            None => true, // Culling disabled = always visible
        }
    }

    /// Clears the occlusion tracker for a new frame.
    ///
    /// Call this at the start of each frame before adding new opaque regions.
    /// If occlusion culling is disabled, this is a no-op.
    pub fn clear_occlusion(&mut self) {
        if let Some(tracker) = &mut self.occlusion_tracker {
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
            self.render_overlay(
                encoder,
                queue,
                output_view,
                sdf_pipeline,
                instance_buffer,
                &quads,
                time,
                None, // Inspector always renders full - no damage optimization
                None,
            )?;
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
}
