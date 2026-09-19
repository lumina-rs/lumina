//! Core compositor implementation.
//!
//! The compositor orchestrates the rendering process:
//! - Building the render graph from the view hierarchy
//! - Managing render passes (scene, blur, composite)
//! - Handling offscreen render targets
//! - Text rendering on top of effects
//! - Automatic HiDPI scaling from logical to physical coordinates

#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]

use std::sync::Arc;

use crate::api::{Color, ColorMatrix, FilterChain};
use crate::backend::buffers::QuadInstance;
#[cfg(feature = "text-sdf")]
use crate::backend::buffers::SdfTextInstance;
#[cfg(feature = "text")]
use crate::backend::buffers::StyledTextInstance;
#[cfg(feature = "text")]
use crate::backend::buffers::TextInstance;
use crate::backend::materials::MaterialCache;
#[cfg(feature = "text-sdf")]
use crate::backend::pipelines::SdfTextPipeline;
#[cfg(feature = "text")]
use crate::backend::pipelines::TextUniforms;
use crate::backend::pipelines::{
    BlitPipeline, BlurPipeline, ColorMatrixParams, ColorMatrixPipeline, DualFilterPipeline,
    FeedbackPipeline, KawasePipeline, MaterialPipeline, Pipeline, PipelineSet, SdfFrameUniforms,
    SdfPipeline, StyledTextPipeline, TextPipeline, VibrantTextPipeline,
};
use crate::backend::render_targets::RenderTargetManager;
use crate::compositor::builder::CompositorBuilder;
use crate::compositor::clip_planning::*;
use crate::compositor::config::BackdropConfig;
use crate::compositor::diagnostics::trace_quad_upload;
#[cfg(feature = "text")]
use crate::compositor::diagnostics::trace_text_upload;
use crate::compositor::error::CompositorError;
use crate::compositor::feedback::FeedbackConfig;
use crate::compositor::occlusion::OcclusionTracker;
use crate::compositor::region_blur_pool::{DEFAULT_MAX_REGIONS, RegionBlurPool};
use crate::compositor::request::{FadeComposite, RttComposite, ScreenComposite};
use crate::compositor::resources::{CompositorResources, InstanceBuffer, ViewTreeTargetPool};
use crate::compositor::state::CompositorState;
#[cfg(feature = "text")]
use crate::compositor::text_builder::TextBuilder;
#[cfg(feature = "text")]
use crate::engine::DamageRegion;
#[cfg(feature = "text")]
use crate::layout::PositionedText;
#[cfg(feature = "text")]
use crate::text::{GlyphAtlas, TextRenderer};
#[cfg(feature = "text-sdf")]
use crate::text::{SdfAtlas, SdfGenerator};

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

    /// Optional frame capture callback for rendering diagnostics.
    frame_capture_callback: Option<crate::compositor::frame_capture::FrameCaptureCallback>,

    /// Monotonically increasing frame counter for frame capture and atlas LRU.
    pub(crate) frame_number: u64,

    /// Cache of content layers for scroll container RTT caching.
    /// Persists across frames — the rebuild counter determines validity.
    pub(crate) content_layer_cache: super::content_layer::ContentLayerCache,

    /// One rendered screen per layer of an in-flight transition, reused while
    /// the screen's content and geometry hold. Emptied the frame no transition
    /// composites, which is what releases the targets.
    pub(crate) screen_snapshots: super::screen_snapshot::ScreenSnapshotCache,

    /// Cache of finished filtered layers (`filter: blur()` results), keyed by a
    /// content fingerprint. Persists across frames so a static filtered element is
    /// rendered + blurred once, then composited from the cached texture.
    pub(crate) layer_filter_cache: super::layer_filter_cache::LayerFilterCache,

    /// GPU timestamp profiler for per-pass GPU execution timing.
    ///
    /// Created when the `gpu-profiler` feature is enabled AND the device
    /// supports `wgpu::Features::TIMESTAMP_QUERY`. When `None`, profiling
    /// falls back to CPU-side timing (existing behavior).
    #[cfg(feature = "gpu-profiler")]
    pub(crate) gpu_timestamps: Option<super::gpu_timestamps::GpuTimestamps>,

    /// Render statistics from the most recent frame.
    ///
    /// Updated at the end of each render call. Used by the profiler
    /// to populate [`FrameProfile`] without reaching into render internals.
    pub(crate) last_render_stats: RenderStats,

    /// Active frame capture tracker for the current render call.
    ///
    /// Created at the start of each top-level render method, populated
    /// by `execute_step` as render passes execute, and finalized at the
    /// end. Stored here so it's accessible at any depth in the call
    /// chain without threading it through every method signature.
    pub(crate) frame_tracker: Option<crate::compositor::frame_capture::FrameCaptureTracker>,

    /// Performance profiler for CPU/GPU timing and frame statistics.
    ///
    /// Created when the `profiler` feature is enabled. Access via
    /// [`profiler()`](Self::profiler) and [`profiler_mut()`](Self::profiler_mut).
    #[cfg(feature = "profiler")]
    pub(crate) profiler: super::profiler::Profiler,
}

/// Lightweight render statistics collected each frame.
///
/// Updated by render methods, read by the profiler for [`FrameProfile`].
#[derive(Debug, Clone, Copy, Default)]
pub struct RenderStats {
    /// Total quad instances rendered.
    pub quad_count: u32,
    /// Total text regions rendered.
    pub text_region_count: u32,
    /// Total draw calls across all passes.
    pub draw_call_count: u32,
    /// Number of render targets used (including offscreen).
    pub render_target_count: u32,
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
    /// let device = Arc::new(device);
    /// let queue = Arc::new(queue);
    /// let compositor = Compositor::new(
    ///     device,
    ///     queue,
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
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
        scale_factor: f32,
    ) -> Result<Self, CompositorError> {
        tracing::info!(
            width,
            height,
            ?surface_format,
            scale_factor,
            "Creating compositor"
        );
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
            frame_capture_callback: None,
            frame_number: 0,
            content_layer_cache: super::content_layer::ContentLayerCache::new(),
            screen_snapshots: super::screen_snapshot::ScreenSnapshotCache::new(),
            layer_filter_cache: super::layer_filter_cache::LayerFilterCache::new(),
            #[cfg(feature = "gpu-profiler")]
            gpu_timestamps: None,
            last_render_stats: RenderStats::default(),
            frame_tracker: None,
            #[cfg(feature = "profiler")]
            profiler: super::profiler::Profiler::new(),
        }
    }

    /// Internal: creates a compositor with specified pre-warming options.
    ///
    /// This is the implementation used by [`CompositorBuilder::build`].
    #[allow(clippy::too_many_arguments, unused_variables)]
    pub(crate) fn new_with_options(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
        scale_factor: f32,
        prewarm_set: Option<PipelineSet>,
        buffer_capacity: usize,
        max_backdrop_regions: Option<usize>,
        enable_text: bool,
        text_locale: Option<&str>,
        glyph_atlas_size: u32,
        glyph_atlas_max_size: u32,
        sdf_atlas_max_size: u32,
        enable_feedback: bool,
    ) -> Result<Self, CompositorError> {
        let mut state =
            CompositorState::with_capacity(width, height, scale_factor, buffer_capacity);
        state.surface_format = Some(surface_format);
        state.stored_device = Some(device.clone());
        state.stored_queue = Some(queue.clone());
        // Store configured max_backdrop_regions for lazy pool initialization
        if let Some(regions) = max_backdrop_regions {
            state.set_max_backdrop_regions(regions);
        }

        // Build resources if prewarm set is provided
        let resources = if let Some(set) = prewarm_set {
            // Required pipelines - SDF and Blit are always needed
            let sdf_pipeline = SdfPipeline::new(&device, &queue, surface_format);
            let blit_pipeline = BlitPipeline::new(&device, surface_format);

            // Separate instance buffers for each render stage
            // This prevents buffer overwrites between passes (see InstanceBuffer docs)
            let background_buffer =
                InstanceBuffer::new(&device, buffer_capacity, "lumina_background");
            let foreground_buffer =
                InstanceBuffer::new(&device, buffer_capacity, "lumina_foreground");
            let solid_region_buffer =
                InstanceBuffer::new(&device, state.solid_region_capacity, "lumina_solid_regions");
            let rtt_buffer = InstanceBuffer::new(&device, buffer_capacity, "lumina_rtt");

            // Render targets for backdrop blur
            let render_targets = RenderTargetManager::new(&device, width, height, surface_format);

            // Optional pipelines based on prewarm set
            let blur_pipeline = if set.contains(Pipeline::Blur) {
                Some(BlurPipeline::new(&device, surface_format))
            } else {
                None
            };

            let kawase_pipeline = if set.contains(Pipeline::Kawase) {
                Some(KawasePipeline::new(&device, surface_format))
            } else {
                None
            };

            let dual_filter_pipeline = if set.contains(Pipeline::DualFilter) {
                Some(DualFilterPipeline::new(&device, surface_format))
            } else {
                None
            };

            let material_pipeline = if set.contains(Pipeline::Material) {
                let regions = max_backdrop_regions.unwrap_or(DEFAULT_MAX_REGIONS);
                Some(MaterialPipeline::new(
                    &device,
                    &queue,
                    surface_format,
                    regions,
                ))
            } else {
                None
            };

            let text_pipeline = if set.contains(Pipeline::Text) {
                Some(TextPipeline::new(&device, &queue, surface_format))
            } else {
                None
            };

            // Create styled text pipeline when text is enabled (for shadow/outline effects)
            #[cfg(feature = "text")]
            let styled_text_pipeline = if enable_text || set.contains(Pipeline::StyledText) {
                Some(StyledTextPipeline::new(&device, &queue, surface_format))
            } else {
                None
            };
            #[cfg(not(feature = "text"))]
            let styled_text_pipeline = if set.contains(Pipeline::StyledText) {
                Some(StyledTextPipeline::new(&device, &queue, surface_format))
            } else {
                None
            };

            let vibrant_text_pipeline = if set.contains(Pipeline::VibrantText) {
                let pipeline = VibrantTextPipeline::new(&device, surface_format);
                pipeline.init_vertex_buffer(&queue);
                Some(pipeline)
            } else {
                None
            };

            // Pre-create region blur pool whenever the material pipeline is
            // present. These two are paired: the material pipeline consumes
            // per-region uniforms from the pool, and every clipped-path
            // backdrop pass assumes the pool exists. Keeping them tied at
            // creation time avoids mid-frame lazy init skew with the
            // current viewport (see: pool dims vs physical_size).
            let region_blur_pool = if material_pipeline.is_some() {
                let (blur_w, blur_h) = crate::compositor::region_blur_pool::slot_size_for(
                    (width, height),
                    state.backdrop_config.capture_scale,
                );
                Some(RegionBlurPool::new(
                    &device,
                    state.max_backdrop_regions,
                    blur_w,
                    blur_h,
                    surface_format,
                ))
            } else {
                None
            };

            // High-level text resources (if enabled and text feature available)
            #[cfg(feature = "text")]
            let (
                text_renderer,
                glyph_atlas,
                text_instance_buffer,
                styled_text_instance_buffer,
                vibrant_text_instance_buffer,
                rtt_text_instance_buffer,
            ) = if enable_text {
                let mut tr = TextRenderer::new_with_locale(text_locale);
                tr.set_scale_factor(scale_factor);

                let atlas = GlyphAtlas::new(&device, glyph_atlas_size, glyph_atlas_max_size);

                // Create text instance buffer (same capacity as quad buffer)
                let text_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina Text Instance Buffer"),
                    size: (buffer_capacity * std::mem::size_of::<TextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });

                // Create styled text instance buffer (StyledTextInstance is 208 bytes)
                let styled_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina Styled Text Instance Buffer"),
                    size: (buffer_capacity * std::mem::size_of::<StyledTextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });

                // Create vibrant text instance buffer (uses TextInstance, same as plain text)
                let vibrant_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina Vibrant Text Instance Buffer"),
                    size: (buffer_capacity * std::mem::size_of::<TextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });

                // Create RTT text instance buffer (separate from main to avoid overwriting during deferred rendering)
                let rtt_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina RTT Text Instance Buffer"),
                    size: (buffer_capacity * std::mem::size_of::<TextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });

                (
                    Some(tr),
                    Some(atlas),
                    Some(text_buffer),
                    Some(styled_buffer),
                    Some(vibrant_buffer),
                    Some(rtt_buffer),
                )
            } else {
                (None, None, None, None, None, None)
            };

            // SDF text resources (when feature enabled and text is enabled)
            #[cfg(feature = "text-sdf")]
            let (
                sdf_text_pipeline,
                sdf_atlas,
                sdf_generator,
                sdf_text_instance_buffer,
                rtt_sdf_text_instance_buffer,
            ) = if enable_text {
                let sdf_text_pipeline = SdfTextPipeline::new(&device, &queue, surface_format);
                let sdf_atlas = SdfAtlas::new(&device, SdfAtlas::DEFAULT_SIZE, sdf_atlas_max_size);
                let sdf_generator = SdfGenerator::new();
                // Create SDF text instance buffer (SdfTextInstance is 192 bytes vs TextInstance's 80)
                let sdf_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina SDF Text Instance Buffer"),
                    size: (buffer_capacity * std::mem::size_of::<SdfTextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                // Dedicated buffer for fade-layer RTT passes (append cursor
                // discipline — see the field docs on CompositorResources).
                let rtt_sdf_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina RTT SDF Text Instance Buffer"),
                    size: (buffer_capacity * std::mem::size_of::<SdfTextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                (
                    Some(sdf_text_pipeline),
                    Some(sdf_atlas),
                    Some(sdf_generator),
                    Some(sdf_buffer),
                    Some(rtt_sdf_buffer),
                )
            } else {
                (None, None, None, None, None)
            };

            // Feedback resources (trails, tunnels, warp effects)
            let (
                feedback_pipeline,
                feedback_texture_a,
                feedback_texture_b,
                feedback_view_a,
                feedback_view_b,
            ) = if enable_feedback || set.contains(Pipeline::Feedback) {
                let feedback_pipeline = FeedbackPipeline::new(&device, surface_format);

                // Create two feedback textures for ping-pong rendering
                let texture_desc = wgpu::TextureDescriptor {
                    label: Some("Lumina Feedback Texture A"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: surface_format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                };

                let texture_a = device.create_texture(&texture_desc);
                let texture_b = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("Lumina Feedback Texture B"),
                    ..texture_desc
                });

                let view_a = texture_a.create_view(&wgpu::TextureViewDescriptor::default());
                let view_b = texture_b.create_view(&wgpu::TextureViewDescriptor::default());

                (
                    Some(feedback_pipeline),
                    Some(texture_a),
                    Some(texture_b),
                    Some(view_a),
                    Some(view_b),
                )
            } else {
                (None, None, None, None, None)
            };

            // Material cache for shared visual properties
            let materials = MaterialCache::new(&device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            // Gradient buffer for advanced multi-stop gradients
            let gradients = crate::backend::gradients::GradientBuffer::new(&device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            // Polygon buffer for shape primitives
            let polygons = crate::backend::polygon_buffer::PolygonBuffer::new(&device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            let styles = crate::backend::style_buffer::StyleBuffer::new(&device);

            // Create combined materials + gradients + polygons + styles bind group
            let materials_gradients_bind_group = sdf_pipeline
                .create_materials_gradients_bind_group(
                    &device,
                    materials.gpu_buffer(),
                    gradients.gpu_buffer(),
                    polygons.gpu_buffer(),
                    styles.gpu_buffer(),
                    materials.shadow_gpu_buffer(),
                );

            let scene_frame_bind_group = sdf_pipeline
                .create_frame_bind_group_with_scene(&device, &render_targets.scene.view);

            Some(CompositorResources {
                sdf_pipeline,
                blit_pipeline,
                render_targets,
                scene_frame_bind_group,
                background_buffer,
                foreground_buffer,
                solid_region_buffer,
                rtt_buffer,
                materials,
                gradients,
                polygons,
                styles,
                materials_gradients_bind_group,
                sdf_stencil_write: None,
                sdf_stencil_test: None,
                clip_stencil_buffer: None,
                clipped_scene_target: None,
                sdf_mask_write: None,
                masked_blit: None,
                alpha_mask_pool: None,
                layer_filter_pool: None,
                isolation_pool: None,
                isolation_add: None,
                layer_filter_composite: None,
                layer_filter_color: None,
                layer_filter_shadow: None,
                layer_filter_pyramid: None,
                backdrop_pyramid: None,
                blur_pipeline,
                kawase_pipeline,
                dual_filter_pipeline,
                material_pipeline,
                text_pipeline,
                styled_text_pipeline,
                vibrant_text_pipeline,
                region_blur_pool,
                #[cfg(feature = "text")]
                text_renderer,
                #[cfg(feature = "text")]
                glyph_atlas,
                #[cfg(feature = "text")]
                text_instance_buffer,
                #[cfg(feature = "text")]
                styled_text_instance_buffer,
                #[cfg(feature = "text")]
                vibrant_text_instance_buffer,
                #[cfg(feature = "text")]
                rtt_text_instance_buffer,
                #[cfg(feature = "text")]
                rtt_text_append_cursor: 0,
                #[cfg(feature = "text-sdf")]
                sdf_text_pipeline,
                #[cfg(feature = "text-sdf")]
                sdf_atlas,
                #[cfg(feature = "text-sdf")]
                sdf_generator,
                #[cfg(feature = "text-sdf")]
                sdf_text_instance_buffer,
                #[cfg(feature = "text-sdf")]
                rtt_sdf_text_instance_buffer,
                #[cfg(feature = "text-sdf")]
                rtt_sdf_text_append_cursor: 0,
                feedback_pipeline,
                feedback_texture_a,
                feedback_texture_b,
                feedback_view_a,
                feedback_view_b,
                color_matrix_pipeline: set
                    .contains(Pipeline::ColorMatrix)
                    .then(|| ColorMatrixPipeline::new(&device, surface_format)),
                output_filter_target: None,
                view_tree_targets: ViewTreeTargetPool::new(surface_format),
            })
        } else {
            None
        };

        // Create GPU timestamp profiler when feature-enabled and device supports it
        #[cfg(feature = "gpu-profiler")]
        let gpu_timestamps = {
            let period = queue.get_timestamp_period();
            match super::gpu_timestamps::GpuTimestamps::new(&device, period) {
                Ok(ts) => {
                    tracing::info!(
                        timestamp_period_ns = period,
                        "GPU timestamp profiling enabled"
                    );
                    Some(ts)
                }
                Err(e) => {
                    tracing::info!("GPU timestamp profiling unavailable: {e}");
                    None
                }
            }
        };

        Ok(Self {
            resources,
            state,
            frame_capture_callback: None,
            frame_number: 0,
            content_layer_cache: super::content_layer::ContentLayerCache::new(),
            screen_snapshots: super::screen_snapshot::ScreenSnapshotCache::new(),
            layer_filter_cache: super::layer_filter_cache::LayerFilterCache::new(),
            #[cfg(feature = "gpu-profiler")]
            gpu_timestamps,
            last_render_stats: RenderStats::default(),
            frame_tracker: None,
            #[cfg(feature = "profiler")]
            profiler: super::profiler::Profiler::new(),
        })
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
        tracing::info!(?set, "Pre-warming pipelines");
        let format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;

        // If resources don't exist yet, create them with required pipelines
        if self.resources.is_none() {
            let (width, height) = self.state.physical_size;
            let sdf_pipeline = SdfPipeline::new(device, queue, format);
            let blit_pipeline = BlitPipeline::new(device, format);

            // Separate instance buffers for each render stage
            let buffer_capacity = self.state.buffer_capacity;
            let background_buffer =
                InstanceBuffer::new(device, buffer_capacity, "lumina_background");
            let foreground_buffer =
                InstanceBuffer::new(device, buffer_capacity, "lumina_foreground");
            let solid_region_buffer = InstanceBuffer::new(
                device,
                self.state.solid_region_capacity,
                "lumina_solid_regions",
            );
            let rtt_buffer = InstanceBuffer::new(device, buffer_capacity, "lumina_rtt");

            let render_targets = RenderTargetManager::new(device, width, height, format);

            let materials = MaterialCache::new(device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            let gradients = crate::backend::gradients::GradientBuffer::new(device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            let polygons = crate::backend::polygon_buffer::PolygonBuffer::new(device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            let styles = crate::backend::style_buffer::StyleBuffer::new(device);

            // Create combined materials + gradients + polygons + styles bind group
            let materials_gradients_bind_group = sdf_pipeline
                .create_materials_gradients_bind_group(
                    device,
                    materials.gpu_buffer(),
                    gradients.gpu_buffer(),
                    polygons.gpu_buffer(),
                    styles.gpu_buffer(),
                    materials.shadow_gpu_buffer(),
                );

            let scene_frame_bind_group =
                sdf_pipeline.create_frame_bind_group_with_scene(device, &render_targets.scene.view);

            self.resources = Some(CompositorResources {
                sdf_pipeline,
                blit_pipeline,
                render_targets,
                scene_frame_bind_group,
                background_buffer,
                foreground_buffer,
                solid_region_buffer,
                rtt_buffer,
                materials,
                gradients,
                polygons,
                styles,
                materials_gradients_bind_group,
                sdf_stencil_write: None,
                sdf_stencil_test: None,
                clip_stencil_buffer: None,
                clipped_scene_target: None,
                sdf_mask_write: None,
                masked_blit: None,
                alpha_mask_pool: None,
                layer_filter_pool: None,
                isolation_pool: None,
                isolation_add: None,
                layer_filter_composite: None,
                layer_filter_color: None,
                layer_filter_shadow: None,
                layer_filter_pyramid: None,
                backdrop_pyramid: None,
                blur_pipeline: None,
                kawase_pipeline: None,
                dual_filter_pipeline: None,
                material_pipeline: None,
                text_pipeline: None,
                styled_text_pipeline: None,
                vibrant_text_pipeline: None,
                region_blur_pool: None,
                // High-level text API not enabled via prewarm_pipelines
                #[cfg(feature = "text")]
                text_renderer: None,
                #[cfg(feature = "text")]
                glyph_atlas: None,
                #[cfg(feature = "text")]
                text_instance_buffer: None,
                #[cfg(feature = "text")]
                styled_text_instance_buffer: None,
                #[cfg(feature = "text")]
                vibrant_text_instance_buffer: None,
                #[cfg(feature = "text")]
                rtt_text_instance_buffer: None,
                #[cfg(feature = "text")]
                rtt_text_append_cursor: 0,
                // SDF text not enabled via prewarm_pipelines
                #[cfg(feature = "text-sdf")]
                sdf_text_pipeline: None,
                #[cfg(feature = "text-sdf")]
                sdf_atlas: None,
                #[cfg(feature = "text-sdf")]
                sdf_generator: None,
                #[cfg(feature = "text-sdf")]
                sdf_text_instance_buffer: None,
                #[cfg(feature = "text-sdf")]
                rtt_sdf_text_instance_buffer: None,
                #[cfg(feature = "text-sdf")]
                rtt_sdf_text_append_cursor: 0,
                // Feedback not enabled via prewarm_pipelines
                feedback_pipeline: None,
                feedback_texture_a: None,
                feedback_texture_b: None,
                feedback_view_a: None,
                feedback_view_b: None,
                color_matrix_pipeline: None,
                output_filter_target: None,
                view_tree_targets: ViewTreeTargetPool::new(format),
            });
        }

        // Now add optional pipelines from the set
        // Safety: resources were just created above if they didn't exist, so this is always Some
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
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
                        let regions = resources
                            .region_blur_pool
                            .as_ref()
                            .map(|p| p.capacity())
                            .unwrap_or(self.state.max_backdrop_regions);
                        resources.material_pipeline =
                            Some(MaterialPipeline::new(device, queue, format, regions));
                        // Pair the pool with the pipeline so downstream
                        // render paths never see a material pipeline without
                        // a matching pool.
                        if resources.region_blur_pool.is_none() {
                            let (blur_w, blur_h) =
                                crate::compositor::region_blur_pool::slot_size_for(
                                    self.state.physical_size,
                                    self.state.backdrop_config.capture_scale,
                                );
                            resources.region_blur_pool =
                                Some(RegionBlurPool::new(device, regions, blur_w, blur_h, format));
                        }
                    }
                }
                Pipeline::VibrantText => {
                    resources.ensure_vibrant_text_pipeline(device, queue);
                }
                Pipeline::Feedback => {
                    if resources.feedback_pipeline.is_none() {
                        let (width, height) = self.state.physical_size;
                        resources.feedback_pipeline = Some(FeedbackPipeline::new(device, format));

                        // Create feedback textures
                        let texture_desc = wgpu::TextureDescriptor {
                            label: Some("Lumina Feedback Texture A"),
                            size: wgpu::Extent3d {
                                width,
                                height,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format,
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                                | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        };

                        let texture_a = device.create_texture(&texture_desc);
                        let texture_b = device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("Lumina Feedback Texture B"),
                            ..texture_desc
                        });

                        resources.feedback_view_a =
                            Some(texture_a.create_view(&wgpu::TextureViewDescriptor::default()));
                        resources.feedback_view_b =
                            Some(texture_b.create_view(&wgpu::TextureViewDescriptor::default()));
                        resources.feedback_texture_a = Some(texture_a);
                        resources.feedback_texture_b = Some(texture_b);
                    }
                }
                Pipeline::ColorMatrix => {
                    if resources.color_matrix_pipeline.is_none() {
                        resources.color_matrix_pipeline =
                            Some(ColorMatrixPipeline::new(device, format));
                    }
                }
                Pipeline::MipPyramid => {
                    if resources.backdrop_pyramid.is_none() {
                        resources.backdrop_pyramid = Some(
                            crate::backend::pipelines::MipPyramidPipeline::new(device, format),
                        );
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
    /// )?;
    /// ```
    pub fn from_device(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Result<Self, CompositorError> {
        let mut state = CompositorState::new(width, height, 1.0);
        state.surface_format = Some(format);
        state.stored_device = Some(device.clone());
        state.stored_queue = Some(queue.clone());
        state.backdrop_enabled = false; // Overlay mode typically doesn't use backdrop

        // Initialize all core pipelines
        let sdf_pipeline = SdfPipeline::new(&device, &queue, format);
        let blit_pipeline = BlitPipeline::new(&device, format);

        // Separate instance buffers for each render stage
        let background_buffer =
            InstanceBuffer::new(&device, state.buffer_capacity, "lumina_background");
        let foreground_buffer =
            InstanceBuffer::new(&device, state.buffer_capacity, "lumina_foreground");
        let solid_region_buffer =
            InstanceBuffer::new(&device, state.solid_region_capacity, "lumina_solid_regions");
        let rtt_buffer = InstanceBuffer::new(&device, state.buffer_capacity, "lumina_rtt");

        let render_targets = RenderTargetManager::new(&device, width, height, format);

        // Initialize optional pipelines (all available for game engine integration)
        let blur_pipeline = Some(BlurPipeline::new(&device, format));
        let kawase_pipeline = Some(KawasePipeline::new(&device, format));
        let dual_filter_pipeline = Some(DualFilterPipeline::new(&device, format));
        let material_pipeline = Some(MaterialPipeline::new(
            &device,
            &queue,
            format,
            state.max_backdrop_regions,
        ));
        let text_pipeline = Some(TextPipeline::new(&device, &queue, format));

        // Material pipeline is always created here, so the region blur
        // pool must be too — they're paired.
        let region_blur_pool = {
            let (blur_w, blur_h) = crate::compositor::region_blur_pool::slot_size_for(
                (width, height),
                state.backdrop_config.capture_scale,
            );
            Some(RegionBlurPool::new(
                &device,
                state.max_backdrop_regions,
                blur_w,
                blur_h,
                format,
            ))
        };

        let materials = MaterialCache::new(&device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let gradients = crate::backend::gradients::GradientBuffer::new(&device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let polygons = crate::backend::polygon_buffer::PolygonBuffer::new(&device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let styles = crate::backend::style_buffer::StyleBuffer::new(&device);

        // Create combined materials + gradients + polygons + styles bind group
        let materials_gradients_bind_group = sdf_pipeline.create_materials_gradients_bind_group(
            &device,
            materials.gpu_buffer(),
            gradients.gpu_buffer(),
            polygons.gpu_buffer(),
            styles.gpu_buffer(),
            materials.shadow_gpu_buffer(),
        );

        let scene_frame_bind_group =
            sdf_pipeline.create_frame_bind_group_with_scene(&device, &render_targets.scene.view);

        let resources = CompositorResources {
            sdf_pipeline,
            blit_pipeline,
            render_targets,
            scene_frame_bind_group,
            background_buffer,
            foreground_buffer,
            solid_region_buffer,
            rtt_buffer,
            materials,
            gradients,
            polygons,
            styles,
            materials_gradients_bind_group,
            sdf_stencil_write: None,
            sdf_stencil_test: None,
            clip_stencil_buffer: None,
            clipped_scene_target: None,
            sdf_mask_write: None,
            masked_blit: None,
            alpha_mask_pool: None,
            layer_filter_pool: None,
            isolation_pool: None,
            isolation_add: None,
            layer_filter_composite: None,
            layer_filter_color: None,
            layer_filter_shadow: None,
            layer_filter_pyramid: None,
            backdrop_pyramid: None,
            blur_pipeline,
            kawase_pipeline,
            dual_filter_pipeline,
            material_pipeline,
            text_pipeline,
            styled_text_pipeline: None,
            vibrant_text_pipeline: None,
            region_blur_pool,
            // High-level text API not enabled via from_device
            // (game engines typically provide their own text management)
            #[cfg(feature = "text")]
            text_renderer: None,
            #[cfg(feature = "text")]
            glyph_atlas: None,
            #[cfg(feature = "text")]
            text_instance_buffer: None,
            #[cfg(feature = "text")]
            styled_text_instance_buffer: None,
            #[cfg(feature = "text")]
            vibrant_text_instance_buffer: None,
            #[cfg(feature = "text")]
            rtt_text_instance_buffer: None,
            #[cfg(feature = "text")]
            rtt_text_append_cursor: 0,
            // SDF text not enabled via from_device
            #[cfg(feature = "text-sdf")]
            sdf_text_pipeline: None,
            #[cfg(feature = "text-sdf")]
            sdf_atlas: None,
            #[cfg(feature = "text-sdf")]
            sdf_generator: None,
            #[cfg(feature = "text-sdf")]
            sdf_text_instance_buffer: None,
            #[cfg(feature = "text-sdf")]
            rtt_sdf_text_instance_buffer: None,
            #[cfg(feature = "text-sdf")]
            rtt_sdf_text_append_cursor: 0,
            // Feedback not enabled via from_device
            feedback_pipeline: None,
            feedback_texture_a: None,
            feedback_texture_b: None,
            feedback_view_a: None,
            feedback_view_b: None,
            color_matrix_pipeline: None,
            output_filter_target: None,
            view_tree_targets: ViewTreeTargetPool::new(format),
        };

        #[cfg(feature = "gpu-profiler")]
        let gpu_timestamps = {
            let period = queue.get_timestamp_period();
            match super::gpu_timestamps::GpuTimestamps::new(&device, period) {
                Ok(ts) => {
                    tracing::info!(
                        timestamp_period_ns = period,
                        "GPU timestamp profiling enabled (from_device)"
                    );
                    Some(ts)
                }
                Err(e) => {
                    tracing::info!("GPU timestamp profiling unavailable (from_device): {e}");
                    None
                }
            }
        };

        Ok(Self {
            resources: Some(resources),
            state,
            frame_capture_callback: None,
            frame_number: 0,
            content_layer_cache: super::content_layer::ContentLayerCache::new(),
            screen_snapshots: super::screen_snapshot::ScreenSnapshotCache::new(),
            layer_filter_cache: super::layer_filter_cache::LayerFilterCache::new(),
            #[cfg(feature = "gpu-profiler")]
            gpu_timestamps,
            last_render_stats: RenderStats::default(),
            frame_tracker: None,
            #[cfg(feature = "profiler")]
            profiler: super::profiler::Profiler::new(),
        })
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

    /// Returns the texture bind group layout for creating texture bind groups.
    ///
    /// Use this with [`TextureManager`](crate::TextureManager) to load textures
    /// that can be rendered by the compositor.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let layout = compositor.texture_bind_group_layout()
    ///     .expect("Compositor not initialized");
    ///
    /// let texture_id = textures.load_png(
    ///     &device,
    ///     &queue,
    ///     layout,
    ///     include_bytes!("image.png"),
    ///     Some("My Image"),
    /// )?;
    /// ```
    ///
    /// # Returns
    ///
    /// Returns `None` if the compositor is not initialized.
    pub fn texture_bind_group_layout(&self) -> Option<&wgpu::BindGroupLayout> {
        self.resources
            .as_ref()
            .map(|r| r.sdf_pipeline.texture_bind_group_layout())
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
        let clamped = scale.max(0.001); // Prevent division by zero
        self.state.scale_factor = clamped;
        self.state.invalidate_plan(); // Physical rect calculations change

        // Propagate to TextRenderer for consistent HiDPI text rendering
        #[cfg(feature = "text")]
        if let Some(ref mut resources) = self.resources
            && let Some(ref mut text_renderer) = resources.text_renderer
        {
            text_renderer.set_scale_factor(clamped);
        }
    }

    /// Returns the current display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.state.scale_factor
    }

    /// Registers a callback that is invoked after each frame render with
    /// a [`FrameCapture`](crate::compositor::frame_capture::FrameCapture)
    /// containing structured metadata about the frame.
    ///
    /// Only one callback can be active at a time; calling this again replaces
    /// the previous callback.
    pub fn on_frame_capture(
        &mut self,
        callback: impl Fn(&crate::compositor::frame_capture::FrameCapture) + Send + 'static,
    ) {
        self.frame_capture_callback = Some(Box::new(callback));
    }

    /// Returns the current frame number (monotonically increasing).
    pub fn frame_number(&self) -> u64 {
        self.frame_number
    }

    /// Returns whether GPU timestamp profiling is active.
    ///
    /// True when the `gpu-profiler` feature is enabled AND the device
    /// supports `TIMESTAMP_QUERY`.
    pub fn has_gpu_profiling(&self) -> bool {
        #[cfg(feature = "gpu-profiler")]
        {
            self.gpu_timestamps.is_some()
        }
        #[cfg(not(feature = "gpu-profiler"))]
        {
            false
        }
    }

    /// Returns the previous frame's GPU timing results.
    ///
    /// Returns `None` if GPU profiling is not active or no readback has
    /// completed yet (first frame after enabling).
    ///
    /// Requires the `gpu-profiler` feature.
    #[cfg(feature = "gpu-profiler")]
    pub fn gpu_frame_timing(&self) -> Option<super::gpu_timestamps::GpuFrameTiming> {
        self.gpu_timestamps.as_ref()?.previous_frame_timing()
    }

    /// Returns a reference to the performance profiler.
    ///
    /// The profiler collects per-frame CPU/GPU timing data and maintains
    /// a rolling history with summary statistics. Use this to build
    /// profiler UIs or export performance data.
    ///
    /// Requires the `profiler` feature.
    #[cfg(feature = "profiler")]
    pub fn profiler(&self) -> &super::profiler::Profiler {
        &self.profiler
    }

    /// Returns a mutable reference to the performance profiler.
    ///
    /// Needed for calling [`Profiler::begin_frame`] and [`Profiler::end_frame`].
    ///
    /// Requires the `profiler` feature.
    #[cfg(feature = "profiler")]
    pub fn profiler_mut(&mut self) -> &mut super::profiler::Profiler {
        &mut self.profiler
    }

    /// Returns text instance cache statistics for the current frame.
    ///
    /// Shows cache hit/miss rates and entry count. Useful for diagnosing
    /// text rendering performance (high miss rates indicate cache thrashing).
    ///
    /// Returns `None` when the `text` feature is disabled.
    #[cfg(feature = "text")]
    pub fn text_cache_stats(&self) -> crate::text::TextInstanceCacheStats {
        self.state.text_instance_cache.frame_stats()
    }

    /// Returns render statistics from the most recent frame.
    ///
    /// Updated at the end of each render call. Includes quad count,
    /// text region count, draw calls, and render target count.
    pub fn render_stats(&self) -> RenderStats {
        self.last_render_stats
    }

    /// Finalizes the active frame capture tracker.
    ///
    /// Takes the tracker, attaches GPU timing, produces a [`FrameCapture`],
    /// updates [`last_render_stats`](Self::last_render_stats) from the
    /// capture data, and invokes the frame capture callback if registered.
    pub(crate) fn finalize_frame_tracker(&mut self) {
        #[allow(unused_mut)]
        let Some(mut tracker) = self.frame_tracker.take() else {
            return;
        };

        // Attach GPU timing from previous frame
        #[cfg(feature = "gpu-profiler")]
        if let Some(ref ts) = self.gpu_timestamps
            && let Some(timing) = ts.previous_frame_timing()
        {
            tracker.set_gpu_timing(timing);
        }

        let capture = tracker.finish();
        capture.trace_summary();

        // Update render stats from the real capture data
        self.last_render_stats = RenderStats {
            quad_count: capture.quad_count,
            text_region_count: capture.text_region_count,
            draw_call_count: capture.phases.iter().map(|p| p.draw_calls).sum(),
            render_target_count: capture.render_target_count,
        };

        if let Some(ref cb) = self.frame_capture_callback {
            cb(&capture);
        }
    }

    /// Sets the debug overlay mode.
    ///
    /// When set to a non-`None` variant, the fragment shader replaces its
    /// normal output with a diagnostic visualization (z-index heatmap,
    /// layer view, material ID, or wireframe).
    ///
    /// Requires the `debug-overlay` feature.
    #[cfg(feature = "debug-overlay")]
    pub fn set_debug_overlay(&mut self, mode: crate::compositor::debug_overlay::DebugOverlayMode) {
        self.state.debug_mode = mode.to_shader_value();
    }

    /// Returns the current debug overlay mode.
    ///
    /// Requires the `debug-overlay` feature.
    #[cfg(feature = "debug-overlay")]
    pub fn debug_overlay(&self) -> crate::compositor::debug_overlay::DebugOverlayMode {
        crate::compositor::debug_overlay::DebugOverlayMode::from_shader_value(self.state.debug_mode)
            .unwrap_or_default()
    }

    /// Enables spring-damped cursor smoothing for Liquid Glass effects.
    ///
    /// When enabled, the cursor position that reaches shaders (for
    /// [`LightingMode::Cursor`](crate::LightingMode::Cursor) highlights and
    /// other cursor-driven effects) trails the real pointer through a spring,
    /// so highlights move with fluid inertia instead of rigid tracking.
    ///
    /// The smoothed position advances once per rendered frame using the
    /// frame's `time`. Calling this again replaces the spring parameters and
    /// restarts smoothing from the next raw cursor sample.
    ///
    /// # Example
    /// ```ignore
    /// // Liquid Glass: gentle trailing highlight
    /// compositor.enable_cursor_smoothing(Transition::GENTLE);
    ///
    /// // Underdamped: highlight "sloshes" past the pointer
    /// compositor.enable_cursor_smoothing(Transition::spring(250.0, 0.6));
    /// ```
    pub fn enable_cursor_smoothing(&mut self, transition: crate::Transition) {
        self.state.cursor_smoothing = Some(crate::backend::cursors::SmoothedCursor::new(
            transition.stiffness,
            transition.damping,
        ));
    }

    /// Disables cursor smoothing; shaders see the raw pointer position again.
    pub fn disable_cursor_smoothing(&mut self) {
        self.state.cursor_smoothing = None;
    }

    /// Returns whether cursor smoothing is currently enabled.
    pub fn cursor_smoothing_enabled(&self) -> bool {
        self.state.cursor_smoothing.is_some()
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

    /// Returns statistics from the most recent delta upload.
    ///
    /// Delta uploads (Phase 11) compare each frame's instance buffer against the
    /// previous frame and upload only changed byte ranges. Use this to monitor
    /// GPU bandwidth savings — a static UI should show 0 `bytes_uploaded`.
    pub fn delta_upload_stats(&self) -> crate::compositor::state::DeltaUploadStats {
        self.state.delta_tracker.stats
    }

    /// Looks up the text hit-test cache for a given key and maps window
    /// coordinates to a byte offset in the text string.
    ///
    /// Returns `None` if no cache exists for the key or if the coordinates
    /// don't resolve to a valid position.
    ///
    /// # Arguments
    /// * `key` - The cache key (typically the view's key from the widget)
    /// * `window_x` - X coordinate in logical pixels
    /// * `window_y` - Y coordinate in logical pixels
    #[cfg(feature = "text")]
    pub fn text_hit_test(&self, key: &str, window_x: f32, window_y: f32) -> Option<usize> {
        self.state
            .text_hit_caches
            .get(key)
            .and_then(|cache| cache.hit_test(window_x, window_y))
    }

    /// Returns a reference to the text hit-test caches.
    ///
    /// Useful for frameworks that need to clone or inspect the cache
    /// (e.g., lumina-ui's thread-local ambient).
    #[cfg(feature = "text")]
    pub fn text_hit_caches(
        &self,
    ) -> &std::collections::HashMap<String, super::state::TextHitCache> {
        &self.state.text_hit_caches
    }

    /// Returns the caret rectangle of the editable text rendered this frame,
    /// in logical window coordinates.
    ///
    /// This is the anchor platform IMEs place their candidate window at. The
    /// [`Renderer`](crate::backend::Renderer) publishes it as
    /// [`PlatformOutput::ime_cursor_rect`](crate::api::PlatformOutput::ime_cursor_rect);
    /// embedders driving the compositor directly can forward it to
    /// `Window::set_ime_cursor_area` themselves. `None` when nothing editable
    /// showed a caret (or the `text` feature is off).
    pub fn ime_caret_rect(&self) -> Option<crate::layout::Rect> {
        #[cfg(feature = "text")]
        {
            self.state.ime_caret_rect
        }
        #[cfg(not(feature = "text"))]
        {
            None
        }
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
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::InitializationFailed`] if resource creation fails.
    pub fn initialize(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
    ) -> Result<(), CompositorError> {
        tracing::info!(width, height, ?surface_format, "Initializing compositor");
        self.state.surface_format = Some(surface_format);
        self.state.physical_size = (width, height);

        // Build all resources
        let sdf_pipeline = SdfPipeline::new(device, queue, surface_format);
        let blit_pipeline = BlitPipeline::new(device, surface_format);

        // Separate instance buffers for each render stage
        let background_buffer =
            InstanceBuffer::new(device, self.state.buffer_capacity, "lumina_background");
        let foreground_buffer =
            InstanceBuffer::new(device, self.state.buffer_capacity, "lumina_foreground");
        let solid_region_buffer = InstanceBuffer::new(
            device,
            self.state.solid_region_capacity,
            "lumina_solid_regions",
        );
        let rtt_buffer = InstanceBuffer::new(device, self.state.buffer_capacity, "lumina_rtt");

        let render_targets = RenderTargetManager::new(device, width, height, surface_format);

        let materials = MaterialCache::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let gradients = crate::backend::gradients::GradientBuffer::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let polygons = crate::backend::polygon_buffer::PolygonBuffer::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let styles = crate::backend::style_buffer::StyleBuffer::new(device);

        // Create combined materials + gradients + polygons + styles bind group
        let materials_gradients_bind_group = sdf_pipeline.create_materials_gradients_bind_group(
            device,
            materials.gpu_buffer(),
            gradients.gpu_buffer(),
            polygons.gpu_buffer(),
            styles.gpu_buffer(),
            materials.shadow_gpu_buffer(),
        );

        // Material pipeline is always created here, so the region blur
        // pool must be too — they're paired.
        let region_blur_pool = {
            let (blur_w, blur_h) = crate::compositor::region_blur_pool::slot_size_for(
                (width, height),
                self.state.backdrop_config.capture_scale,
            );
            Some(RegionBlurPool::new(
                device,
                self.state.max_backdrop_regions,
                blur_w,
                blur_h,
                surface_format,
            ))
        };

        let scene_frame_bind_group =
            sdf_pipeline.create_frame_bind_group_with_scene(device, &render_targets.scene.view);

        self.resources = Some(CompositorResources {
            sdf_pipeline,
            blit_pipeline,
            render_targets,
            scene_frame_bind_group,
            background_buffer,
            foreground_buffer,
            solid_region_buffer,
            rtt_buffer,
            materials,
            gradients,
            polygons,
            styles,
            materials_gradients_bind_group,
            sdf_stencil_write: None,
            sdf_stencil_test: None,
            clip_stencil_buffer: None,
            clipped_scene_target: None,
            sdf_mask_write: None,
            masked_blit: None,
            alpha_mask_pool: None,
            layer_filter_pool: None,
            isolation_pool: None,
            isolation_add: None,
            layer_filter_composite: None,
            layer_filter_color: None,
            layer_filter_shadow: None,
            layer_filter_pyramid: None,
            backdrop_pyramid: None,
            blur_pipeline: Some(BlurPipeline::new(device, surface_format)),
            kawase_pipeline: Some(KawasePipeline::new(device, surface_format)),
            dual_filter_pipeline: Some(DualFilterPipeline::new(device, surface_format)),
            material_pipeline: Some(MaterialPipeline::new(
                device,
                queue,
                surface_format,
                self.state.max_backdrop_regions,
            )),
            text_pipeline: Some(TextPipeline::new(device, queue, surface_format)),
            styled_text_pipeline: None,
            vibrant_text_pipeline: None,
            region_blur_pool,
            // High-level text API not enabled via initialize
            // Use CompositorBuilder::with_text() for the high-level text API
            #[cfg(feature = "text")]
            text_renderer: None,
            #[cfg(feature = "text")]
            glyph_atlas: None,
            #[cfg(feature = "text")]
            text_instance_buffer: None,
            #[cfg(feature = "text")]
            styled_text_instance_buffer: None,
            #[cfg(feature = "text")]
            vibrant_text_instance_buffer: None,
            #[cfg(feature = "text")]
            rtt_text_instance_buffer: None,
            #[cfg(feature = "text")]
            rtt_text_append_cursor: 0,
            // SDF text not enabled via initialize
            #[cfg(feature = "text-sdf")]
            sdf_text_pipeline: None,
            #[cfg(feature = "text-sdf")]
            sdf_atlas: None,
            #[cfg(feature = "text-sdf")]
            sdf_generator: None,
            #[cfg(feature = "text-sdf")]
            sdf_text_instance_buffer: None,
            #[cfg(feature = "text-sdf")]
            rtt_sdf_text_instance_buffer: None,
            #[cfg(feature = "text-sdf")]
            rtt_sdf_text_append_cursor: 0,
            // Feedback not enabled via initialize
            feedback_pipeline: None,
            feedback_texture_a: None,
            feedback_texture_b: None,
            feedback_view_a: None,
            feedback_view_b: None,
            color_matrix_pipeline: None,
            output_filter_target: None,
            view_tree_targets: ViewTreeTargetPool::new(surface_format),
        });

        Ok(())
    }

    /// Returns a reference to the text pipeline.
    pub fn text_pipeline(&self) -> Option<&TextPipeline> {
        self.resources
            .as_ref()
            .and_then(|r| r.text_pipeline.as_ref())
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
        tracing::debug!(width, height, "Compositor resized");
        self.state.physical_size = (width, height);
        if let Some(ref mut resources) = self.resources {
            resources.render_targets.resize(device, width, height);
            // The scene target may have been swapped for a new bucket size;
            // rebuild the caustic-shadow frame bind group against its view.
            resources.scene_frame_bind_group = resources
                .sdf_pipeline
                .create_frame_bind_group_with_scene(device, &resources.render_targets.scene.view);
            // Resize the region blur pool for the new scene; a frame with a
            // larger capture scale re-fits it before capturing.
            if let Some(ref mut pool) = resources.region_blur_pool {
                let (blur_w, blur_h) = crate::compositor::region_blur_pool::slot_size_for(
                    (width, height),
                    self.state.backdrop_config.capture_scale,
                );
                pool.resize(device, blur_w, blur_h);
            }
        }
        // Blur pool textures changed — cached results are invalid
        self.state.blur_cache.clear();
        // Content layer RTT textures are allocated at the old viewport size.
        // Rendering with new viewport_size uniform into old-sized textures
        // causes stretching. Drop them so fresh textures are allocated.
        self.content_layer_cache.clear();
        // Cached filtered layers were rasterised at the old size/format; drop them.
        self.layer_filter_cache.clear();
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

    /// Sets a whole-frame output filter — a CSS `filter`-style colour grade
    /// (grayscale, sepia, brightness, hue-rotate, …) applied as a final
    /// post-process over the entire composited frame.
    ///
    /// The frame is composited to an offscreen target and a single colour-matrix
    /// pass writes the graded result to the output. Pre-warm
    /// [`Pipeline::ColorMatrix`](crate::backend::pipelines::Pipeline::ColorMatrix)
    /// to avoid a one-time shader compile on the first filtered frame. Accepts a
    /// single [`Filter`](crate::Filter) or a [`FilterChain`]; use
    /// [`clear_output_filter`](Self::clear_output_filter) to remove it.
    pub fn set_output_filter(&mut self, filter: impl Into<FilterChain>) {
        self.state.output_filter = Some(filter.into());
    }

    /// Removes the whole-frame output filter, if any.
    pub fn clear_output_filter(&mut self) {
        self.state.output_filter = None;
    }

    /// Returns the active whole-frame output filter, if set.
    pub fn output_filter(&self) -> Option<&FilterChain> {
        self.state.output_filter.as_ref()
    }

    /// The folded colour matrix for the active output filter, or `None` when no
    /// filter is set or it folds to a no-op. `None` means "render straight to the
    /// target"; `Some` means a colour-matrix finalize pass is required.
    pub(crate) fn active_output_filter_matrix(
        &self,
    ) -> Option<(ColorMatrix, crate::backend::BlendSpace)> {
        let chain = self.state.output_filter.as_ref()?;
        if chain.is_empty() {
            return None;
        }
        let matrix = chain.to_color_matrix();
        (!matrix.is_identity()).then_some((matrix, chain.filter_space))
    }

    /// Ensures the offscreen scene target for the output filter exists at the
    /// given size and the surface format, recreating it on change. Returns a
    /// clone of its view (cheap, `Arc`-backed) for use as a render target.
    pub(crate) fn ensure_output_filter_target(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<wgpu::TextureView, CompositorError> {
        let format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        let needs_recreate = match &resources.output_filter_target {
            Some(rt) => rt.width != width || rt.height != height || rt.format != format,
            None => true,
        };
        if needs_recreate {
            resources.output_filter_target =
                Some(crate::backend::render_targets::RenderTarget::new(
                    device,
                    width,
                    height,
                    format,
                    Some("Output Filter Scene Target"),
                ));
        }
        Ok(resources
            .output_filter_target
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?
            .view
            .clone())
    }

    /// Writes a fully-composed offscreen scene to the real output `target`.
    ///
    /// When a whole-frame output filter is active this is the single
    /// colour-matrix pass that applies it; otherwise it is a verbatim opaque copy
    /// (identical to the clipped path's finalize). `source_view` must be a
    /// sampleable, exact-size copy of the frame — partially-transparent edges are
    /// preserved by the opaque (non-blending) copy.
    pub(crate) fn finalize_scene_to_target(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source_view: &wgpu::TextureView,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        let folded = self.active_output_filter_matrix();
        let format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        match folded {
            Some((matrix, filter_space)) => {
                // Lazily compile the colour-matrix pipeline if it wasn't
                // pre-warmed, so setting a filter always takes effect (the cost
                // is a one-time shader compile on the first filtered frame).
                if resources.color_matrix_pipeline.is_none() {
                    resources.color_matrix_pipeline =
                        Some(ColorMatrixPipeline::new(device, format));
                }
                let pipeline = resources
                    .color_matrix_pipeline
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                pipeline.encode(
                    encoder,
                    device,
                    &ColorMatrixParams {
                        source: source_view,
                        target,
                        matrix: &matrix,
                        clear: false,
                        filter_space,
                    },
                );
            }
            None => {
                resources.blit_pipeline.encode_copy_opaque_isolated(
                    encoder,
                    queue,
                    device,
                    &crate::backend::pipelines::BlitCopyParams {
                        source: source_view,
                        target,
                        source_rect: None,
                        tint: [1.0, 1.0, 1.0, 1.0],
                        scissor_rect: None,
                        corner_radii: [0.0; 4],
                        dest_rect: None,
                        clear: false,
                        viewport_width: width,
                        viewport_height: height,
                    },
                );
            }
        }
        Ok(())
    }

    /// Sets the backdrop blur effect configuration.
    pub fn set_backdrop_config(&mut self, config: BackdropConfig) {
        self.state.backdrop_config = config;
    }

    /// Returns the current backdrop configuration.
    pub fn backdrop_config(&self) -> &BackdropConfig {
        &self.state.backdrop_config
    }

    /// The blend space the render format implies — derived, never stored,
    /// so configuration can never disagree with what the hardware does
    /// (see [`BlendSpace::of_format`](crate::backend::BlendSpace::of_format)).
    /// `Linear` until the compositor is initialized with a format.
    pub fn blend_space(&self) -> crate::backend::BlendSpace {
        self.state
            .surface_format
            .map(crate::backend::BlendSpace::of_format)
            .unwrap_or_default()
    }

    /// Sets the maximum number of simultaneous backdrop regions.
    ///
    /// Raises (or lowers) the whole capacity chain in one call: the configured
    /// value used for lazy initialization, the per-region blur texture pool, and
    /// the material pipeline's region uniform buffer. All three must agree —
    /// a pool larger than the uniform buffer would blur regions the composite
    /// pass has no slot to draw.
    ///
    /// Frames that ask for more regions than this render the excess without
    /// blur rather than failing; see
    /// [`CompositorState::budget_backdrop_regions`](crate::compositor::CompositorState::budget_backdrop_regions).
    ///
    /// Call this between frames — it invalidates every [`RegionIndex`] and
    /// cached blur result held from the current one.
    ///
    /// # Arguments
    /// * `device` - The WGPU device
    /// * `max_regions` - Maximum number of simultaneous regions, clamped to
    ///   `1..=`[`MAX_REGIONS_LIMIT`](crate::compositor::MAX_REGIONS_LIMIT)
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor hasn't
    /// been initialized.
    ///
    /// [`RegionIndex`]: crate::backend::pipelines::RegionIndex
    pub fn set_max_backdrop_regions(
        &mut self,
        device: &wgpu::Device,
        max_regions: usize,
    ) -> Result<(), CompositorError> {
        let max_regions = crate::compositor::clamp_max_regions(max_regions);
        let format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        let (blur_w, blur_h) = crate::compositor::region_blur_pool::slot_size_for(
            self.state.physical_size,
            self.state.backdrop_config.capture_scale,
        );

        resources.region_blur_pool = Some(RegionBlurPool::new(
            device,
            max_regions,
            blur_w,
            blur_h,
            format,
        ));

        if let Some(ref mut material_pipeline) = resources.material_pipeline {
            material_pipeline.set_max_regions(device, max_regions);
        }

        self.state.set_max_backdrop_regions(max_regions);
        // Pool recreated — cached blur results are invalid
        self.state.blur_cache.clear();
        Ok(())
    }

    /// Returns the number of backdrop regions this compositor can blur in one
    /// frame, or `None` if it has no backdrop machinery yet (uninitialized, or
    /// built without the material pipeline).
    ///
    /// Regions past this count still render — they just skip the blur. See
    /// [`set_max_backdrop_regions`](Self::set_max_backdrop_regions).
    pub fn max_backdrop_regions(&self) -> Option<usize> {
        let resources = self.resources.as_ref()?;
        resources.region_blur_pool.as_ref()?;
        Some(resources.backdrop_region_capacity())
    }

    // ========================================================================
    // Feedback Effect API
    // ========================================================================

    /// Enables feedback effects with the specified configuration.
    ///
    /// Feedback creates render-to-texture effects:
    /// - **Trails**: Previous frames fade gradually, leaving ghost images
    /// - **Tunnels**: Zoom and rotation create infinite tunnel effects
    /// - **Warp**: Radial, swirl, and wave distortions
    ///
    /// Requires the compositor to be built with `.with_feedback()`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::FeedbackConfig;
    ///
    /// // Classic tunnel effect
    /// compositor.enable_feedback(FeedbackConfig::tunnel());
    ///
    /// // Simple motion trails
    /// compositor.enable_feedback(FeedbackConfig::trails());
    ///
    /// // Custom configuration
    /// compositor.enable_feedback(FeedbackConfig {
    ///     decay: 0.95,
    ///     zoom: 1.02,
    ///     rotation: 0.5_f32.to_radians(),
    ///     ..Default::default()
    /// });
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if feedback support was not
    /// enabled during compositor creation (use `.with_feedback()` in the builder).
    pub fn enable_feedback(&mut self, config: FeedbackConfig) -> Result<(), CompositorError> {
        tracing::info!(?config, "Enabling feedback effects");
        // Check if feedback resources are available
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        if resources.feedback_pipeline.is_none() {
            return Err(CompositorError::InitializationFailed(
                "Feedback support not enabled. Use CompositorBuilder::with_feedback() to enable."
                    .to_string(),
            ));
        }

        self.state.feedback_config = Some(config);
        self.state.feedback_needs_clear = true; // Clear on first frame
        self.state.invalidate_plan(); // Plan structure changed
        Ok(())
    }

    /// Disables feedback effects.
    ///
    /// After calling this, no feedback pass will be rendered and the current
    /// frame will not be fed back to the next frame.
    pub fn disable_feedback(&mut self) {
        self.state.feedback_config = None;
        self.state.invalidate_plan(); // Plan structure changed
    }

    /// Updates the feedback configuration without resetting the feedback buffer.
    ///
    /// Use this to animate feedback parameters smoothly (e.g., changing zoom
    /// or warp strength based on audio input).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // React to audio intensity
    /// let intensity = audio.bass_intensity();
    /// let mut config = FeedbackConfig::tunnel();
    /// config.zoom = 1.0 + 0.05 * intensity;
    /// config.rotation = 0.01 * intensity;
    /// compositor.update_feedback(config);
    /// ```
    ///
    /// Note: For animated feedback, the cached render plan is invalidated each
    /// frame the config changes. This is correct but provides no caching benefit.
    /// For maximum performance with static UIs, avoid calling this every frame.
    pub fn update_feedback(&mut self, config: FeedbackConfig) {
        if self.state.feedback_config.is_some() {
            self.state.feedback_config = Some(config);
            self.state.invalidate_plan(); // Config values embedded in plan
        }
    }

    /// Returns true if feedback effects are currently enabled.
    pub fn feedback_enabled(&self) -> bool {
        self.state.feedback_config.is_some()
    }

    /// Returns the current feedback configuration, or None if disabled.
    pub fn feedback_config(&self) -> Option<&FeedbackConfig> {
        self.state.feedback_config.as_ref()
    }

    /// Returns true if feedback support was enabled during creation.
    ///
    /// Even if this returns true, feedback effects won't render until
    /// [`enable_feedback`](Self::enable_feedback) is called.
    pub fn has_feedback_support(&self) -> bool {
        self.resources
            .as_ref()
            .map(|r| r.has_feedback_support())
            .unwrap_or(false)
    }

    /// Clears the feedback buffers.
    ///
    /// Call this to reset accumulated feedback effects (e.g., when starting
    /// a new visualization or changing scenes).
    pub fn clear_feedback(&mut self) {
        self.state.feedback_needs_clear = true;
    }

    /// Returns a reference to the render target manager.
    pub fn render_targets(&self) -> Option<&RenderTargetManager> {
        self.resources.as_ref().map(|r| &r.render_targets)
    }

    /// Returns a reference to the material cache.
    ///
    /// Use this to inspect materials. For adding or modifying materials,
    /// use [`materials_mut`](Self::materials_mut).
    pub fn materials(&self) -> Option<&MaterialCache> {
        self.resources.as_ref().map(|r| &r.materials)
    }

    /// Returns a mutable reference to the material cache.
    ///
    /// Use this to add materials with gradients, borders, shadows, and other effects.
    /// Materials are referenced by ID from [`QuadInstance::material()`](crate::QuadInstance::material).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Material, Color};
    ///
    /// // Add a gradient material
    /// let gradient_id = compositor.materials_mut()
    ///     .expect("compositor initialized")
    ///     .get_or_insert(
    ///         Material::new()
    ///             .gradient(Color::linear(0.2, 0.2, 0.3, 1.0), Color::linear(0.1, 0.1, 0.15, 1.0), 90.0)
    ///             .build()
    ///     );
    ///
    /// // Use in a quad
    /// let background = QuadInstance::new()
    ///     .at(0.0, 0.0)
    ///     .size(width, height)
    ///     .material(gradient_id);
    /// ```
    pub fn materials_mut(&mut self) -> Option<&mut MaterialCache> {
        self.resources.as_mut().map(|r| &mut r.materials)
    }

    /// Clears all cached materials, resetting the material buffer.
    ///
    /// Use this for applications with many dynamically-animated materials that
    /// would otherwise accumulate (e.g., particle systems with per-frame shadow
    /// colors). Most applications don't need this - the material cache uses
    /// content hashing to deduplicate identical materials automatically.
    ///
    /// **Note:** This invalidates all previously returned material IDs. Call this
    /// at the start of a frame, before creating new materials.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // For visualizers with animated particle effects
    /// fn render_frame(&mut self) {
    ///     // Clear at frame start - animated shadows create unique materials
    ///     compositor.clear_materials();
    ///
    ///     // Create particle quads with dynamic shadow colors
    ///     let quads: Vec<Quad> = particles.iter().map(|p| {
    ///         Quad::new()
    ///             .at(p.x, p.y)
    ///             .size(p.size, p.size)
    ///             .shadow(p.size * 0.5, p.color.with_alpha(p.alpha), [0.0, 0.0])
    ///     }).collect();
    ///
    ///     compositor.render(...)?;
    /// }
    /// ```
    pub fn clear_materials(&mut self) {
        if let Some(resources) = self.resources.as_mut() {
            resources.materials.clear();
        }
    }

    /// Returns a reference to the gradient buffer.
    ///
    /// Use this to inspect gradients. For adding gradients,
    /// use [`gradients_mut`](Self::gradients_mut).
    pub fn gradients(&self) -> Option<&crate::backend::gradients::GradientBuffer> {
        self.resources.as_ref().map(|r| &r.gradients)
    }

    /// Returns a mutable reference to the gradient buffer.
    ///
    /// Use this to add advanced multi-stop gradients. Gradients are referenced
    /// by ID from [`Material::advanced_gradient()`](crate::Material::advanced_gradient).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Gradient, Material, Color};
    ///
    /// // Create a multi-stop sunset gradient
    /// let sunset = Gradient::linear(45.0)
    ///     .stop(Color::hex("#FF6B6B"), 0.0)
    ///     .stop(Color::hex("#FFE66D"), 0.5)
    ///     .stop(Color::hex("#845EC2"), 1.0)
    ///     .in_oklab()  // Perceptually smooth transitions
    ///     .build();
    ///
    /// // Add to gradient buffer and get ID
    /// let gradient_id = compositor.gradients_mut()
    ///     .expect("compositor initialized")
    ///     .add(sunset);
    ///
    /// // Use in a material
    /// let material_id = compositor.materials_mut()
    ///     .expect("compositor initialized")
    ///     .get_or_insert(Material::new().advanced_gradient(gradient_id).build());
    /// ```
    pub fn gradients_mut(&mut self) -> Option<&mut crate::backend::gradients::GradientBuffer> {
        self.resources.as_mut().map(|r| &mut r.gradients)
    }

    /// Returns a mutable reference to the polygon buffer.
    ///
    /// Use this to register polygon shapes (triangles, stars, callouts, etc.)
    /// for GPU rendering. Polygons are referenced by ID from [`QuadInstance::polygon_id`].
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Shape, PolygonData};
    ///
    /// // Create a triangle shape
    /// let triangle = Shape::triangle(TriangleDirection::Down);
    ///
    /// // Add polygon data to buffer and get ID
    /// if let Some(polygons) = compositor.polygons_mut() {
    ///     if let Some(data) = PolygonData::from_shape(&triangle) {
    ///         let polygon_id = polygons.add(data);
    ///         // Use polygon_id in QuadInstance.polygon_id
    ///     }
    /// }
    /// ```
    pub fn polygons_mut(&mut self) -> Option<&mut crate::backend::polygon_buffer::PolygonBuffer> {
        self.resources.as_mut().map(|r| &mut r.polygons)
    }

    /// Clears all registered polygons, resetting the polygon buffer.
    ///
    /// Use this at the start of a frame if you have many dynamically-generated
    /// shapes. Most applications don't need this - use `Quad::to_instance()`
    /// which handles polygon registration automatically.
    ///
    /// **Note:** This invalidates all previously returned polygon IDs. Call this
    /// at the start of a frame, before creating new shapes.
    pub fn clear_polygons(&mut self) {
        if let Some(resources) = self.resources.as_mut() {
            resources.polygons.clear();
        }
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
    // `textures` and `scale` feed the text passes, gated inside.
    #[cfg_attr(not(feature = "text"), allow(unused_variables))]
    pub fn render_to_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
        time: f32,
        textures: Option<&crate::backend::textures::TextureManager>,
    ) -> Result<(), CompositorError> {
        let _span =
            tracing::trace_span!("Compositor::render_to_view", quads = quads.len()).entered();

        // Start frame capture tracker
        let mut tracker =
            crate::compositor::frame_capture::FrameCaptureTracker::new(self.frame_number + 1);
        tracker.add_quads(quads.len() as u32);
        #[cfg(feature = "text")]
        tracker.add_text_regions(self.state.queued_text.len() as u32);
        tracker.set_render_target_count(1);
        self.frame_tracker = Some(tracker);

        // Begin the frame's style epoch if no prep pass (an RTT loop in the
        // same encoder) already did, then mark the frame consumed so the
        // next one starts afresh. Every in-tree caller submits this call's
        // encoder before the next compositor entry runs, which is what makes
        // the immediate reset safe — the next entry's clear cannot outrun
        // this call's recorded passes.
        self.prepare_frame_styles();
        self.state.frame_resources_prepared = false;

        // Prepare the owned instance buffers for this frame (reset append
        // cursors + clear the debug overlapping-write log). Any RTT passes
        // wrote `rtt_buffer` before this terminal call; clearing here readies
        // it for the next frame without masking an intra-frame double-write,
        // which would already have tripped during the RTT loop.
        if let Some(resources) = self.resources.as_mut() {
            resources.begin_frame();
        }

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        // Advance LRU clock and perform deferred atlas/buffer growth before any text work
        #[cfg(feature = "text")]
        {
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            if let Some(ref mut resources) = self.resources {
                let mut atlas_grew = false;
                if let Some(ref mut atlas) = resources.glyph_atlas {
                    atlas_grew |= atlas.begin_frame(self.frame_number, &device, &queue);
                }
                #[cfg(feature = "text-sdf")]
                if let Some(ref mut sdf_atlas) = resources.sdf_atlas {
                    atlas_grew |= sdf_atlas.begin_frame(self.frame_number, &device, &queue);
                }
                if atlas_grew {
                    Self::clear_text_bind_group_caches(resources);
                }
                Self::grow_text_buffers_if_needed(&mut self.state, resources, &device);
            }
        }

        // Convert clear_color to wgpu::Color. Clear values are linear-light
        // at the API; the blend space decides what the pass must write (a
        // gamma target stores raw bytes, so dark clears need encoding here).
        let wgpu_clear_color = clear_color
            .map(|c| {
                self.blend_space().clear_color(wgpu::Color {
                    r: c.r as f64,
                    g: c.g as f64,
                    b: c.b as f64,
                    a: c.a as f64,
                })
            })
            .unwrap_or(wgpu::Color::TRANSPARENT);

        // Sync materials, gradients, and polygons to GPU
        // This is critical - without this, gradient/material data isn't uploaded
        {
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            if let Some(resources) = self.resources.as_mut() {
                let mat_sync = resources
                    .materials
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                let grad_sync = resources
                    .gradients
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                let poly_sync = resources
                    .polygons
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;

                // Only rebuild bind group if any buffer was reallocated
                // Note: style sync is deferred until after quad upload populates the style buffer
                if mat_sync.needs_bind_group_rebuild()
                    || grad_sync.needs_bind_group_rebuild()
                    || poly_sync.needs_bind_group_rebuild()
                {
                    resources.materials_gradients_bind_group = resources
                        .sdf_pipeline
                        .create_materials_gradients_bind_group(
                            &device,
                            resources.materials.gpu_buffer(),
                            resources.gradients.gpu_buffer(),
                            resources.polygons.gpu_buffer(),
                            resources.styles.gpu_buffer(),
                            resources.materials.shadow_gpu_buffer(),
                        );
                }

                // Update material pipeline's polygon buffer when polygon data changes.
                // Must trigger on Updated (not just Reallocated) because the material
                // pipeline starts with a default empty buffer that must be replaced
                // with the real polygon buffer on the first sync.
                if !matches!(poly_sync, crate::backend::SyncResult::NoChanges)
                    && let Some(ref mut material_pipeline) = resources.material_pipeline
                {
                    material_pipeline
                        .update_polygon_buffer(&device, resources.polygons.gpu_buffer());
                }
            }
        }

        // Prepare frame uniforms
        let frame_uniforms = SdfFrameUniforms::without_cursor([width as f32, height as f32], time)
            .with_blend_space(self.blend_space())
            .with_debug_mode(self.state.debug_mode)
            .with_scale(self.state.scale_factor);
        let frame_uniforms_offset = {
            let queue = self
                .state
                .stored_queue
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .write_frame_uniforms(queue, &frame_uniforms)
        };

        // =========================================================================
        // Unified rendering: interleave quads and text by z-index (painter's algorithm)
        // =========================================================================
        #[cfg(feature = "text")]
        {
            use crate::compositor::state::{RenderBatch, SortedRenderData};

            // Include ALL text (vibrant and non-vibrant) in z-sorted batches
            let all_text = std::mem::take(&mut self.state.queued_text);

            // Generate edit decoration quads (caret, selection) before sorting
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let edit_quads =
                crate::compositor::render::text_helpers::generate_edit_decoration_quads(
                    &mut self.state,
                    resources,
                    &all_text,
                );
            let merged_quads;
            let all_quads: &[QuadInstance] = if edit_quads.is_empty() {
                quads
            } else {
                merged_quads = quads.iter().copied().chain(edit_quads).collect::<Vec<_>>();
                &merged_quads
            };

            // Sort all items by z-index and group into batches
            // Vibrant text will be separated into VibrantText batches by from_items()
            let mut render_data = SortedRenderData::from_items(all_quads, all_text);

            // Inject any pending RTT composites (from render_to_view_with_rtt)
            for composite in std::mem::take(&mut self.state.pending_rtt_composites) {
                render_data.insert_texture_quad(
                    composite.target_index,
                    composite.dest_rect,
                    composite.opacity,
                    composite.corner_radii,
                    composite.z_index,
                    composite.content_size,
                );
            }

            // Store global max_z for text rendering functions to use
            self.state.current_max_z = Some(render_data.max_z);

            // Upload ALL sorted quads to GPU buffer ONCE
            // Use global z range for consistent normalization between quads and text
            if !render_data.sorted_quads.is_empty() {
                let device = self
                    .state
                    .stored_device
                    .clone()
                    .ok_or(CompositorError::NotInitialized)?;
                let queue = self
                    .state
                    .stored_queue
                    .clone()
                    .ok_or(CompositorError::NotInitialized)?;
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                // `background_buffer` is bound via `.slice()` fresh each frame — no
                // bind group holds a long-lived reference — so the reallocation
                // signal from `scale_and_upload_to_buffer_with_z_range` is dropped here.
                self.state.scale_and_upload_to_buffer_with_z_range(
                    &device,
                    &queue,
                    &mut resources.background_buffer,
                    &mut resources.styles,
                    &render_data.sorted_quads,
                    Some(render_data.min_z),
                    Some(render_data.max_z),
                );
            }

            // Sync styles to GPU after quad upload populated them
            {
                let device = self
                    .state
                    .stored_device
                    .clone()
                    .ok_or(CompositorError::NotInitialized)?;
                let queue = self
                    .state
                    .stored_queue
                    .clone()
                    .ok_or(CompositorError::NotInitialized)?;
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let style_sync = resources
                    .styles
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                if style_sync.needs_bind_group_rebuild() {
                    resources.materials_gradients_bind_group = resources
                        .sdf_pipeline
                        .create_materials_gradients_bind_group(
                            &device,
                            resources.materials.gpu_buffer(),
                            resources.gradients.gpu_buffer(),
                            resources.polygons.gpu_buffer(),
                            resources.styles.gpu_buffer(),
                            resources.materials.shadow_gpu_buffer(),
                        );
                }
            }

            // =========================================================================
            // PRE-PASS: Accumulate ALL text glyph instances BEFORE any render passes
            // =========================================================================
            // This is critical because buffer writes are immediate but render passes
            // are deferred. Without this pre-pass, each text batch would overwrite the
            // previous batch's data in the instance buffer.
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .clone()
                .ok_or(CompositorError::NotInitialized)?;

            // Collect text batch ranges: (batch_index, plain_start, plain_count, styled_start, styled_count)
            // A batch may have both plain and styled text, tracked separately
            let mut text_batch_ranges: Vec<(usize, u32, u32, u32, u32)> = Vec::new();
            // Collect vibrant text batch ranges: (batch_index, start, count, config)
            let mut vibrant_batch_ranges: Vec<(
                usize,
                u32,
                u32,
                crate::api::text_content::VibrantTextConfig,
            )> = Vec::new();
            self.state.scaled_text_buffer.clear();
            self.state.scaled_styled_text_buffer.clear();
            self.state.scaled_vibrant_text_buffer.clear();

            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Text(text_items) => {
                        let plain_start = self.state.scaled_text_buffer.len() as u32;
                        let styled_start = self.state.scaled_styled_text_buffer.len() as u32;

                        // Accumulate glyph instances for this batch, separating plain from styled
                        for text in text_items {
                            let resources = self
                                .resources
                                .as_mut()
                                .ok_or(CompositorError::NotInitialized)?;
                            let text_renderer = resources
                                .text_renderer
                                .as_mut()
                                .ok_or(CompositorError::TextNotEnabled)?;
                            let glyph_atlas = resources
                                .glyph_atlas
                                .as_mut()
                                .ok_or(CompositorError::TextNotEnabled)?;

                            let buffer =
                                crate::compositor::render::text_helpers::create_text_buffer(
                                    text_renderer,
                                    text,
                                );

                            let z = text.z_index;

                            // Subtree scale: scale glyph quads relative to text origin
                            let ts = text.text_scale;
                            let has_ts = (ts - 1.0).abs() >= 0.001;
                            let origin = text.position;

                            if let Some(mut style) = text.style {
                                // Styled text - uses different buffer and pipeline
                                style.letter_spacing = text.letter_spacing;
                                let instances = text_renderer.prepare_buffer_styled(
                                    &buffer,
                                    glyph_atlas,
                                    &queue,
                                    text.position,
                                    style,
                                );

                                if (scale - 1.0).abs() >= 0.001 {
                                    self.state.scaled_styled_text_buffer.extend(
                                        instances.iter().map(|i| {
                                            let base = if has_ts {
                                                crate::compositor::render::text::scale_styled_glyph(
                                                    i, ts, origin,
                                                )
                                            } else {
                                                *i
                                            };
                                            let mut scaled = base.scaled(scale);
                                            scaled.z_index[0] = z;
                                            scaled
                                        }),
                                    );
                                } else {
                                    self.state
                                        .scaled_styled_text_buffer
                                        .extend(instances.into_iter().map(|mut i| {
                                        if has_ts {
                                            i = crate::compositor::render::text::scale_styled_glyph(
                                                &i, ts, origin,
                                            );
                                        }
                                        i.z_index[0] = z;
                                        i
                                    }));
                                }
                            } else {
                                // Plain text
                                let instances = text_renderer.prepare_buffer_spaced(
                                    &buffer,
                                    glyph_atlas,
                                    &queue,
                                    text.position,
                                    text.color.into(),
                                    text.letter_spacing,
                                );

                                if (scale - 1.0).abs() >= 0.001 {
                                    self.state.scaled_text_buffer.extend(instances.iter().map(
                                        |i| {
                                            let base = if has_ts {
                                                crate::compositor::render::text::scale_plain_glyph(
                                                    i, ts, origin,
                                                )
                                            } else {
                                                *i
                                            };
                                            let mut scaled = base.scaled(scale);
                                            scaled.z_index[0] = z;
                                            scaled
                                        },
                                    ));
                                } else {
                                    self.state
                                        .scaled_text_buffer
                                        .extend(instances.into_iter().map(|mut i| {
                                        if has_ts {
                                            i = crate::compositor::render::text::scale_plain_glyph(
                                                &i, ts, origin,
                                            );
                                        }
                                        i.z_index[0] = z;
                                        i
                                    }));
                                }
                            }
                        }

                        let plain_count = self.state.scaled_text_buffer.len() as u32 - plain_start;
                        let styled_count =
                            self.state.scaled_styled_text_buffer.len() as u32 - styled_start;
                        if plain_count > 0 || styled_count > 0 {
                            text_batch_ranges.push((
                                batch_idx,
                                plain_start,
                                plain_count,
                                styled_start,
                                styled_count,
                            ));
                        }
                    }
                    RenderBatch::TextureQuad { .. } | RenderBatch::ForeignTextureQuad { .. } => {
                        // Texture quads have no text to accumulate - rendered via blit in the render loop
                    }
                    RenderBatch::VibrantText(text_items) => {
                        let vibrant_start = self.state.scaled_vibrant_text_buffer.len() as u32;
                        // Use the first item's config for this batch (consecutive vibrant texts share config)
                        let config = text_items
                            .first()
                            .and_then(|t| t.vibrant)
                            .unwrap_or_default();

                        for text in text_items {
                            let resources = self
                                .resources
                                .as_mut()
                                .ok_or(CompositorError::NotInitialized)?;
                            let text_renderer = resources
                                .text_renderer
                                .as_mut()
                                .ok_or(CompositorError::TextNotEnabled)?;
                            let glyph_atlas = resources
                                .glyph_atlas
                                .as_mut()
                                .ok_or(CompositorError::TextNotEnabled)?;

                            let buffer =
                                crate::compositor::render::text_helpers::create_text_buffer(
                                    text_renderer,
                                    text,
                                );

                            let instances = text_renderer.prepare_buffer_spaced(
                                &buffer,
                                glyph_atlas,
                                &queue,
                                text.position,
                                text.color.into(),
                                text.letter_spacing,
                            );

                            let ts = text.text_scale;
                            let has_ts = (ts - 1.0).abs() >= 0.001;
                            let origin = text.position;
                            let z = text.z_index;
                            if (scale - 1.0).abs() >= 0.001 {
                                self.state
                                    .scaled_vibrant_text_buffer
                                    .extend(instances.iter().map(|i| {
                                        let base = if has_ts {
                                            crate::compositor::render::text::scale_plain_glyph(
                                                i, ts, origin,
                                            )
                                        } else {
                                            *i
                                        };
                                        let mut scaled = base.scaled(scale);
                                        scaled.z_index[0] = z;
                                        scaled
                                    }));
                            } else {
                                self.state.scaled_vibrant_text_buffer.extend(
                                    instances.into_iter().map(|mut i| {
                                        if has_ts {
                                            i = crate::compositor::render::text::scale_plain_glyph(
                                                &i, ts, origin,
                                            );
                                        }
                                        i.z_index[0] = z;
                                        i
                                    }),
                                );
                            }
                        }

                        let vibrant_count =
                            self.state.scaled_vibrant_text_buffer.len() as u32 - vibrant_start;
                        if vibrant_count > 0 {
                            vibrant_batch_ranges.push((
                                batch_idx,
                                vibrant_start,
                                vibrant_count,
                                config,
                            ));
                        }
                    }
                    RenderBatch::Quads { .. } => {
                        // Quads are handled separately - already uploaded to GPU
                    }
                }
            }

            // Normalize z_index values and upload ALL text instances ONCE
            let max_z = render_data.max_z;
            let z_scale = if max_z > 0.0 { 0.999 / max_z } else { 1.0 };

            // Upload plain text instances
            if !self.state.scaled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_text_buffer {
                    inst.z_index[0] *= z_scale;
                }

                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let text_instance_buffer = resources
                    .text_instance_buffer
                    .as_ref()
                    .ok_or(CompositorError::TextNotEnabled)?;
                let total_instances = self
                    .state
                    .clamp_text_instances(self.state.scaled_text_buffer.len(), "plain");

                trace_text_upload(total_instances as u32, "plain");
                queue.write_buffer(
                    text_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_text_buffer[..total_instances]),
                );
            }

            // Upload styled text instances
            if !self.state.scaled_styled_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_styled_text_buffer {
                    inst.z_index[0] *= z_scale;
                }

                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let styled_text_instance_buffer = resources
                    .styled_text_instance_buffer
                    .as_ref()
                    .ok_or(CompositorError::TextNotEnabled)?;
                let total_instances = self
                    .state
                    .clamp_text_instances(self.state.scaled_styled_text_buffer.len(), "styled");

                trace_text_upload(total_instances as u32, "styled");
                queue.write_buffer(
                    styled_text_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..total_instances]),
                );
            }

            // Upload vibrant text instances
            if !self.state.scaled_vibrant_text_buffer.is_empty() {
                for inst in &mut self.state.scaled_vibrant_text_buffer {
                    inst.z_index[0] *= z_scale;
                }

                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let vibrant_instance_buffer = resources
                    .vibrant_text_instance_buffer
                    .as_ref()
                    .ok_or(CompositorError::TextNotEnabled)?;
                let total_instances = self
                    .state
                    .clamp_text_instances(self.state.scaled_vibrant_text_buffer.len(), "vibrant");

                trace_text_upload(total_instances as u32, "vibrant");
                queue.write_buffer(
                    vibrant_instance_buffer,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_vibrant_text_buffer[..total_instances]),
                );
            }

            // =========================================================================
            // RENDER PASS: Interleave quad, text, and vibrant text batches in z-order
            // =========================================================================
            // Track if we've rendered anything yet (first batch clears, rest load)
            let mut first_batch = true;
            let mut text_range_idx = 0;
            let mut vibrant_range_idx = 0;

            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                match batch {
                    RenderBatch::Quads { start, count } => {
                        self.render_quad_batch_to_view(
                            encoder,
                            target,
                            *start,
                            *count,
                            wgpu_clear_color,
                            frame_uniforms_offset,
                            [width as f32, height as f32],
                            first_batch,
                            textures,
                        )?;
                        first_batch = false;
                    }
                    RenderBatch::Text(_) => {
                        // Find the pre-computed ranges for this text batch
                        if text_range_idx < text_batch_ranges.len() {
                            let (
                                range_batch_idx,
                                plain_start,
                                plain_count,
                                styled_start,
                                styled_count,
                            ) = text_batch_ranges[text_range_idx];
                            if range_batch_idx == batch_idx {
                                // Render plain text instances
                                if plain_count > 0 {
                                    self.render_text_instance_range(
                                        &device,
                                        encoder,
                                        target,
                                        plain_start,
                                        plain_count,
                                        wgpu_clear_color,
                                        first_batch,
                                        width,
                                        height,
                                    )?;
                                    first_batch = false;
                                }
                                // Render styled text instances
                                if styled_count > 0 {
                                    self.render_styled_text_instance_range(
                                        &device,
                                        encoder,
                                        target,
                                        styled_start,
                                        styled_count,
                                        wgpu_clear_color,
                                        first_batch,
                                        width,
                                        height,
                                    )?;
                                    first_batch = false;
                                }
                            }
                            text_range_idx += 1;
                        }
                    }
                    RenderBatch::VibrantText(_) => {
                        // Find the pre-computed ranges for this vibrant text batch
                        if vibrant_range_idx < vibrant_batch_ranges.len() {
                            let (range_batch_idx, start, count, config) =
                                vibrant_batch_ranges[vibrant_range_idx];
                            if range_batch_idx == batch_idx && count > 0 {
                                // Blit current output to scene texture for backdrop sampling
                                self.blit_output_to_scene(
                                    &device, &queue, encoder, target, width, height,
                                )?;

                                // Render vibrant text instances from pre-accumulated buffer
                                self.render_vibrant_text_instance_range(
                                    &device,
                                    encoder,
                                    target,
                                    start,
                                    count,
                                    &config,
                                    first_batch,
                                    width,
                                    height,
                                    [0.0, 0.0],
                                )?;
                                first_batch = false;
                            }
                            vibrant_range_idx += 1;
                        }
                    }
                    RenderBatch::TextureQuad {
                        target_index,
                        dest_rect,
                        opacity,
                        corner_radii,
                        content_size,
                        ..
                    } => {
                        // Blit offscreen ViewTree texture to output
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        if *target_index < resources.view_tree_targets.active_count() {
                            // Fill the background with the caller's clear color, then
                            // composite the RTT content over it (clear: false → Load).
                            if first_batch {
                                Self::clear_view_background(encoder, target, wgpu_clear_color);
                            }
                            let rtt_target = resources.view_tree_targets.get(*target_index);
                            // Compute source UV rect based on content size vs actual texture size
                            let source_rect = [
                                0.0,
                                0.0,
                                content_size[0] / rtt_target.width as f32,
                                content_size[1] / rtt_target.height as f32,
                            ];
                            resources.blit_pipeline.encode_positioned(
                                encoder,
                                &device,
                                &crate::backend::pipelines::BlitPositionedParams {
                                    source_premultiplied: true,
                                    source: &rtt_target.view,
                                    target,
                                    source_rect,
                                    dest_rect: *dest_rect,
                                    viewport_size: [width as f32, height as f32],
                                    opacity: *opacity,
                                    corner_radii: *corner_radii,
                                    clear: false,
                                },
                            );
                            first_batch = false;
                        } else {
                            tracing::warn!(
                                target_index,
                                "TextureQuad references invalid target_index"
                            );
                        }
                    }
                    RenderBatch::ForeignTextureQuad {
                        view,
                        dest_rect,
                        opacity,
                        ..
                    } => {
                        // Blit foreign texture to output at its z-position
                        if first_batch {
                            Self::clear_view_background(encoder, target, wgpu_clear_color);
                        }
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        resources.blit_pipeline.encode_positioned(
                            encoder,
                            &device,
                            &crate::backend::pipelines::BlitPositionedParams {
                                source_premultiplied: false,
                                source: view,
                                target,
                                source_rect: [0.0, 0.0, 1.0, 1.0],
                                dest_rect: *dest_rect,
                                viewport_size: [width as f32, height as f32],
                                opacity: *opacity,
                                corner_radii: [0.0; 4],
                                clear: false,
                            },
                        );
                        first_batch = false;
                    }
                }
            }

            // If no batches were rendered, clear the screen
            if first_batch {
                let _render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Clear Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu_clear_color),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            }
        }

        // Non-text feature: the same sorted-batch compositing as the text
        // arm, minus the glyph passes — quads render through the
        // style-indexed instancing path and RTT/foreign composites blit at
        // their z-positions. A `None` clear color keeps the overlay
        // semantic: the first pass loads existing content instead of
        // clearing over it.
        #[cfg(not(feature = "text"))]
        {
            use crate::compositor::state::{RenderBatch, SortedRenderData};

            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .clone()
                .ok_or(CompositorError::NotInitialized)?;

            let mut render_data = SortedRenderData::from_quads(quads);

            // Inject any pending RTT composites (from render_to_view_with_rtt)
            for composite in std::mem::take(&mut self.state.pending_rtt_composites) {
                render_data.insert_texture_quad(
                    composite.target_index,
                    composite.dest_rect,
                    composite.opacity,
                    composite.corner_radii,
                    composite.z_index,
                    composite.content_size,
                );
            }

            if !render_data.sorted_quads.is_empty() {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                self.state.scale_and_upload_to_buffer_with_z_range(
                    &device,
                    &queue,
                    &mut resources.background_buffer,
                    &mut resources.styles,
                    &render_data.sorted_quads,
                    Some(render_data.min_z),
                    Some(render_data.max_z),
                );
                let mat_sync = resources
                    .materials
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                let grad_sync = resources
                    .gradients
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                let poly_sync = resources
                    .polygons
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                let style_sync = resources
                    .styles
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                if mat_sync.needs_bind_group_rebuild()
                    || grad_sync.needs_bind_group_rebuild()
                    || poly_sync.needs_bind_group_rebuild()
                    || style_sync.needs_bind_group_rebuild()
                {
                    resources.materials_gradients_bind_group = resources
                        .sdf_pipeline
                        .create_materials_gradients_bind_group(
                            &device,
                            resources.materials.gpu_buffer(),
                            resources.gradients.gpu_buffer(),
                            resources.polygons.gpu_buffer(),
                            resources.styles.gpu_buffer(),
                            resources.materials.shadow_gpu_buffer(),
                        );
                }
            }

            // `first_clear` is true while the first written pass should clear:
            // only when the caller asked for a clear color at all.
            let mut first_batch = true;
            let first_clear = clear_color.is_some();
            for batch in &render_data.batches {
                match batch {
                    RenderBatch::Quads { start, count } => {
                        self.render_quad_batch_to_view(
                            encoder,
                            target,
                            *start,
                            *count,
                            wgpu_clear_color,
                            frame_uniforms_offset,
                            [width as f32, height as f32],
                            first_batch && first_clear,
                            textures,
                        )?;
                        first_batch = false;
                    }
                    RenderBatch::TextureQuad {
                        target_index,
                        dest_rect,
                        opacity,
                        corner_radii,
                        content_size,
                        ..
                    } => {
                        // Blit offscreen ViewTree texture to output
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        if *target_index < resources.view_tree_targets.active_count() {
                            // Fill the background with the caller's clear color, then
                            // composite the RTT content over it (clear: false → Load).
                            if first_batch && first_clear {
                                Self::clear_view_background(encoder, target, wgpu_clear_color);
                            }
                            let rtt_target = resources.view_tree_targets.get(*target_index);
                            // Compute source UV rect based on content size vs actual texture size
                            let source_rect = [
                                0.0,
                                0.0,
                                content_size[0] / rtt_target.width as f32,
                                content_size[1] / rtt_target.height as f32,
                            ];
                            resources.blit_pipeline.encode_positioned(
                                encoder,
                                &device,
                                &crate::backend::pipelines::BlitPositionedParams {
                                    source_premultiplied: true,
                                    source: &rtt_target.view,
                                    target,
                                    source_rect,
                                    dest_rect: *dest_rect,
                                    viewport_size: [width as f32, height as f32],
                                    opacity: *opacity,
                                    corner_radii: *corner_radii,
                                    clear: false,
                                },
                            );
                            first_batch = false;
                        } else {
                            tracing::warn!(
                                target_index,
                                "TextureQuad references invalid target_index"
                            );
                        }
                    }
                    RenderBatch::ForeignTextureQuad {
                        view,
                        dest_rect,
                        opacity,
                        ..
                    } => {
                        // Blit foreign texture to output at its z-position
                        if first_batch && first_clear {
                            Self::clear_view_background(encoder, target, wgpu_clear_color);
                        }
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        resources.blit_pipeline.encode_positioned(
                            encoder,
                            &device,
                            &crate::backend::pipelines::BlitPositionedParams {
                                source_premultiplied: false,
                                source: view,
                                target,
                                source_rect: [0.0, 0.0, 1.0, 1.0],
                                dest_rect: *dest_rect,
                                viewport_size: [width as f32, height as f32],
                                opacity: *opacity,
                                corner_radii: [0.0; 4],
                                clear: false,
                            },
                        );
                        first_batch = false;
                    }
                }
            }

            // If no batches were rendered, honor a requested clear.
            if first_batch && first_clear {
                Self::clear_view_background(encoder, target, wgpu_clear_color);
            }
        }

        self.finalize_frame_tracker();
        Ok(())
    }

    /// Renders quads and RTT composites to a view.
    ///
    /// This method is used when rendering ViewTrees with RenderTransform.
    /// RTT composites are texture quads that contain pre-rendered ViewTree content.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder
    /// * `target` - Target texture view
    /// * `quads` - Quads to render directly
    /// * `rtt_composites` - Pre-rendered ViewTree textures to composite
    /// * `clear_color` - Optional clear color
    /// * `time` - Animation time
    pub fn render_to_view_with_rtt(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        rtt_composites: &[RttComposite],
        clear_color: Option<Color>,
        time: f32,
        textures: Option<&crate::backend::textures::TextureManager>,
    ) -> Result<(), CompositorError> {
        let _span = tracing::trace_span!(
            "Compositor::render_to_view_with_rtt",
            quads = quads.len(),
            rtt_composites = rtt_composites.len()
        )
        .entered();

        // Advance LRU clock and perform deferred atlas/buffer growth before any text work
        #[cfg(feature = "text")]
        {
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            if let Some(ref mut resources) = self.resources {
                let mut atlas_grew = false;
                if let Some(ref mut atlas) = resources.glyph_atlas {
                    atlas_grew |= atlas.begin_frame(self.frame_number, &device, &queue);
                }
                #[cfg(feature = "text-sdf")]
                if let Some(ref mut sdf_atlas) = resources.sdf_atlas {
                    atlas_grew |= sdf_atlas.begin_frame(self.frame_number, &device, &queue);
                }
                if atlas_grew {
                    Self::clear_text_bind_group_caches(resources);
                }
                Self::grow_text_buffers_if_needed(&mut self.state, resources, &device);
            }
        }

        // Inject RTT composites as TextureQuad batches into the sorted render data
        // This ensures proper z-ordering with other content
        for composite in rtt_composites {
            self.state.pending_rtt_composites.push(*composite);
        }

        // Render using the standard method (which will pick up pending_rtt_composites)
        self.render_to_view(encoder, target, quads, clear_color, time, textures)
    }

    /// Clears `target` to `color` in a dedicated pass.
    ///
    /// Used before compositing an RTT texture as the first batch: the blit's own
    /// clear is transparent, so without this the background outside the RTT
    /// content reads back as alpha=0 instead of the caller's clear color.
    fn clear_view_background(
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        color: wgpu::Color,
    ) {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("RTT Composite Background Clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
            multiview_mask: None,
        });
    }

    /// Renders a range of quads to a view (helper for render_to_view unified batching).
    #[allow(clippy::too_many_arguments)]
    fn render_quad_batch_to_view(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        clear_color: wgpu::Color,
        frame_uniforms_offset: u32,
        viewport_size: [f32; 2],
        is_first: bool,
        textures: Option<&crate::backend::textures::TextureManager>,
    ) -> Result<(), CompositorError> {
        if count == 0 {
            return Ok(());
        }

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let load_op = if is_first {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Quad Batch Pass"),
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
            multiview_mask: None,
        });

        // Set viewport - important for RTT where texture may be larger
        render_pass.set_viewport(0.0, 0.0, viewport_size[0], viewport_size[1], 0.0, 1.0);

        render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
        render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
        render_pass.set_bind_group(
            2,
            resources.sdf_pipeline.frame_uniforms_bind_group(),
            &[frame_uniforms_offset],
        );
        render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, resources.background_buffer.slice());

        crate::compositor::texture_batching::draw_textured_instances(
            &mut render_pass,
            &self.state.scaled_quad_buffer,
            start,
            count,
            &resources.materials,
            textures,
            None,
            resources.sdf_pipeline.dummy_texture_bind_group(),
        );

        Ok(())
    }

    /// Renders a range of pre-uploaded text instances.
    ///
    /// This method is used by the unified render_to_view batching system where all
    /// text glyph instances are pre-accumulated and uploaded once before any render
    /// passes. Each text batch then renders its corresponding instance range.
    ///
    /// # Arguments
    /// * `device` - The GPU device
    /// * `encoder` - Command encoder for GPU commands
    /// * `target` - Target texture view to render to
    /// * `start` - Starting instance index in the text instance buffer
    /// * `count` - Number of instances to render
    /// * `clear_color` - Background clear color (used if is_first)
    /// * `is_first` - Whether this is the first render pass (clears target)
    /// * `width` - Target width in pixels
    /// * `height` - Target height in pixels
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_text_instance_range(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        clear_color: wgpu::Color,
        is_first: bool,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        use crate::TextUniforms;

        // Clamp range to buffer capacity (batch ranges may exceed uploaded instance count
        // when text_buffer_needs_growth is set and growth hasn't happened yet)
        let cap = self.state.text_buffer_capacity as u32;
        let count = if start >= cap {
            0
        } else {
            count.min(cap - start)
        };

        if count == 0 {
            return Ok(());
        }

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let text_pipeline = resources
            .text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let text_instance_buffer = resources
            .text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        // Update uniforms
        let text_uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());
        let text_uniforms_offset = text_pipeline.write_uniforms(&queue, &text_uniforms);

        // Ensure atlas bind group is ready
        let atlas_bind_group_key =
            text_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
        let Some(atlas_bind_group) =
            text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
        else {
            return Ok(());
        };

        // Create render pass
        let load_op = if is_first {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        #[cfg(feature = "gpu-profiler")]
        let query = self
            .gpu_timestamps
            .as_ref()
            .map(|ts| ts.begin_pass_query("text_instance_range", encoder));
        #[cfg(feature = "gpu-profiler")]
        let timestamp_writes = query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes());

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Text Instance Range Pass"),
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
            timestamp_writes: {
                #[cfg(feature = "gpu-profiler")]
                {
                    timestamp_writes
                }
                #[cfg(not(feature = "gpu-profiler"))]
                {
                    None
                }
            },
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(
            0,
            text_pipeline.uniform_bind_group(),
            &[text_uniforms_offset],
        );
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, text_instance_buffer.slice(..));
        render_pass.draw(0..6, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Renders a range of pre-uploaded styled text instances.
    ///
    /// Similar to `render_text_instance_range` but for styled text (with shadow/outline effects).
    /// Uses the StyledTextPipeline and styled_text_instance_buffer.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_styled_text_instance_range(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        clear_color: wgpu::Color,
        is_first: bool,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        use crate::TextUniforms;

        // Clamp range to buffer capacity (batch ranges may exceed uploaded instance count
        // when text_buffer_needs_growth is set and growth hasn't happened yet)
        let cap = self.state.text_buffer_capacity as u32;
        let count = if start >= cap {
            0
        } else {
            count.min(cap - start)
        };

        if count == 0 {
            return Ok(());
        }

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let styled_pipeline =
            resources
                .styled_text_pipeline
                .as_ref()
                .ok_or(CompositorError::RenderFailed(
                    "StyledTextPipeline not initialized".to_string(),
                ))?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let styled_instance_buffer = resources
            .styled_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        // Update uniforms
        let text_uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());
        let text_uniforms_offset = styled_pipeline.write_uniforms(&queue, &text_uniforms);

        // Ensure atlas bind group is ready
        let atlas_bind_group_key =
            styled_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
        let Some(atlas_bind_group) =
            styled_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
        else {
            return Ok(());
        };

        // Create render pass
        let load_op = if is_first {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        #[cfg(feature = "gpu-profiler")]
        let query = self
            .gpu_timestamps
            .as_ref()
            .map(|ts| ts.begin_pass_query("styled_text_instance_range", encoder));
        #[cfg(feature = "gpu-profiler")]
        let timestamp_writes = query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes());

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Styled Text Instance Range Pass"),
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
            timestamp_writes: {
                #[cfg(feature = "gpu-profiler")]
                {
                    timestamp_writes
                }
                #[cfg(not(feature = "gpu-profiler"))]
                {
                    None
                }
            },
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(styled_pipeline.pipeline());
        render_pass.set_bind_group(
            0,
            styled_pipeline.uniform_bind_group(),
            &[text_uniforms_offset],
        );
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, styled_instance_buffer.slice(..));
        render_pass.draw(0..6, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Blits the current output to the scene texture for vibrant text backdrop sampling.
    ///
    /// This must be called before each VibrantText batch so the shader can sample
    /// the correct backdrop (all content rendered so far at lower z-indices).
    #[cfg(feature = "text")]
    pub(super) fn blit_output_to_scene(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        use crate::backend::pipelines::BlitCopyParams;

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let scene_view = &resources.render_targets.scene.view;

        // Blit output → scene texture using isolated method (avoids uniform buffer conflicts)
        resources.blit_pipeline.encode_copy_isolated(
            encoder,
            queue,
            device,
            &BlitCopyParams {
                source: output,
                target: scene_view,
                source_rect: None, // Full texture
                tint: [1.0, 1.0, 1.0, 1.0],
                scissor_rect: None,
                corner_radii: [0.0; 4],
                dest_rect: None,
                clear: false, // Load existing scene content
                viewport_width: width,
                viewport_height: height,
            },
        );

        Ok(())
    }

    /// Composites foreign textures into the output.
    ///
    /// For each foreign texture with a destination rectangle, encodes a
    /// positioned blit from the foreign texture to the output view.
    /// Foreign textures are blitted in z-index order.
    ///
    /// This is called automatically by `Frame::present()` for `Renderer` users.
    /// Compositor-level users (game engines, OS shells) can call this directly.
    pub fn composite_foreign_textures(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        mut composites: Vec<crate::api::ForeignComposite>,
        viewport_size: [f32; 2],
    ) -> Result<(), CompositorError> {
        use crate::backend::pipelines::BlitPositionedParams;

        if composites.is_empty() {
            return Ok(());
        }

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        // Sort by z-index so they layer correctly
        composites.sort_by(|a, b| {
            a.z_index
                .partial_cmp(&b.z_index)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        for composite in &composites {
            resources.blit_pipeline.encode_positioned(
                encoder,
                device,
                &BlitPositionedParams {
                    source_premultiplied: false,
                    source: &composite.view,
                    target: output,
                    source_rect: [0.0, 0.0, 1.0, 1.0], // Full source texture
                    dest_rect: composite.dest_rect,
                    viewport_size,
                    opacity: composite.opacity,
                    corner_radii: [0.0; 4],
                    clear: false, // Load existing content
                },
            );
        }

        Ok(())
    }

    /// Renders a range of pre-uploaded vibrant text instances.
    ///
    /// Vibrant text automatically adapts color based on backdrop luminance.
    /// The scene texture must be populated with current content before calling this.
    ///
    /// # Arguments
    /// * `device` - GPU device for bind group creation
    /// * `encoder` - Command encoder for render commands
    /// * `target` - Output texture view
    /// * `start` - Start index in vibrant instance buffer
    /// * `count` - Number of instances to render
    /// * `config` - Vibrant text configuration (colors, thresholds)
    /// * `is_first` - Whether this is the first render pass
    /// * `width` - Target width in pixels
    /// * `height` - Target height in pixels
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_vibrant_text_instance_range(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        config: &crate::api::text_content::VibrantTextConfig,
        is_first: bool,
        width: u32,
        height: u32,
        viewport_offset: [f32; 2],
    ) -> Result<(), CompositorError> {
        use crate::backend::pipelines::VibrantTextUniforms;

        // Clamp range to buffer capacity (batch ranges may exceed uploaded instance count
        // when text_buffer_needs_growth is set and growth hasn't happened yet)
        let cap = self.state.text_buffer_capacity as u32;
        let count = if start >= cap {
            0
        } else {
            count.min(cap - start)
        };

        if count == 0 {
            return Ok(());
        }

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let vibrant_pipeline = resources
            .vibrant_text_pipeline
            .as_ref()
            .ok_or(CompositorError::VibrantTextPipelineNotInitialized)?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let vibrant_instance_buffer = resources
            .vibrant_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let scene_view = &resources.render_targets.scene.view;
        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        // Backdrop scale is [1.0, 1.0] because blit_output_to_scene stretches the
        // viewport content to fill the entire (bucketed) scene texture. The screen_pos
        // UV from the vertex shader maps directly to the scene texture UV.
        let backdrop_scale = [1.0_f32, 1.0_f32];

        // Update uniforms with this config
        let uniforms = VibrantTextUniforms {
            viewport_size: [width as f32, height as f32],
            backdrop_scale,
            primary_color: config.primary_color,
            secondary_color: config.secondary_color,
            vibrancy_params: [
                config.lum_min,
                config.lum_max,
                config.contrast_boost,
                0.0, // reserved
            ],
            viewport_offset,
            _padding: [0.0, 0.0],
        };
        let vibrant_uniforms_offset = vibrant_pipeline.write_uniforms(&queue, &uniforms);

        // Create bind groups for atlas and backdrop
        let atlas_key = vibrant_pipeline.get_atlas_bind_group(device, glyph_atlas.texture_view());
        let atlas_bind_group = vibrant_pipeline
            .get_cached_atlas_bind_group(atlas_key)
            .ok_or(CompositorError::NotInitialized)?;

        let backdrop_key = vibrant_pipeline.get_backdrop_bind_group(device, scene_view);
        let backdrop_bind_group = vibrant_pipeline
            .get_cached_backdrop_bind_group(backdrop_key)
            .ok_or(CompositorError::NotInitialized)?;

        // Create render pass
        let load_op = if is_first {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        #[cfg(feature = "gpu-profiler")]
        let query = self
            .gpu_timestamps
            .as_ref()
            .map(|ts| ts.begin_pass_query("vibrant_text_instance_range", encoder));
        #[cfg(feature = "gpu-profiler")]
        let timestamp_writes = query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes());

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Vibrant Text Instance Range Pass"),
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
            timestamp_writes: {
                #[cfg(feature = "gpu-profiler")]
                {
                    timestamp_writes
                }
                #[cfg(not(feature = "gpu-profiler"))]
                {
                    None
                }
            },
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(vibrant_pipeline.pipeline());
        render_pass.set_bind_group(
            0,
            vibrant_pipeline.uniform_bind_group(),
            &[vibrant_uniforms_offset],
        );
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_bind_group(2, &*backdrop_bind_group, &[]);
        render_pass.set_vertex_buffer(0, vibrant_pipeline.vertex_buffer_slice());
        render_pass.set_vertex_buffer(1, vibrant_instance_buffer.slice(..));
        render_pass.draw(0..6, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Returns the set of scroll container keys with valid content layer caches.
    ///
    /// Pass this to [`ViewTree::generate_clipped_scene_with_cache`] to skip
    /// generating quads/text for containers that will be blitted from cache.
    pub fn valid_content_layer_keys(
        &self,
        rebuild_counter: u64,
    ) -> std::collections::HashSet<String> {
        self.content_layer_cache.valid_keys(rebuild_counter)
    }

    /// Returns the scroll container keys whose cached content layers can
    /// serve *this frame*: per-container validity at the current interpolated
    /// offsets (epoch + quiescent render + offset within coverage), stale
    /// descendant offsets and the nesting rule accounted for.
    ///
    /// This is the renderer's per-frame decision; pass the result to
    /// [`ViewTree::generate_clipped_scene_with_cache`].
    pub fn valid_content_layer_keys_for_frame(
        &self,
        tree: &crate::layout::ViewTree,
        alpha: f32,
        rebuild_counter: u64,
    ) -> std::collections::HashSet<String> {
        self.content_layer_cache.valid_keys_for_frame(
            tree,
            alpha,
            rebuild_counter,
            self.state.scale_factor,
        )
    }

    /// Returns true if the content layer cache has no entries.
    ///
    /// Used in tests to verify that resize properly clears stale RTT textures.
    pub fn content_layer_cache_is_empty(&self) -> bool {
        self.content_layer_cache.is_empty()
    }

    /// Returns and resets the layer-filter cache `(hits, misses)` since the last call.
    ///
    /// Lets tests assert that a static filtered element is rendered + blurred once
    /// (a miss) and then composited from cache (hits) on subsequent frames.
    pub fn take_layer_filter_cache_stats(&mut self) -> (u32, u32) {
        self.layer_filter_cache.take_stats()
    }

    /// Blits the cached textures of the scroll containers in `keys` into the
    /// scene at their visible windows. Cache entries own their target via
    /// Arc, so both fresh and cached containers have a live texture to blit
    /// from; a key without a `ScrollContainerInfo` this frame is skipped.
    #[allow(clippy::too_many_arguments)]
    fn blit_scroll_containers<'k>(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        scene_view: &wgpu::TextureView,
        keys: impl Iterator<Item = &'k String>,
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        scale: f32,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        for key in keys {
            if let Some(entry) = self.content_layer_cache.get(key)
                && let Some(ref rtt) = entry.target
                && let Some(resources) = self.resources.as_ref()
            {
                // The blit destination is the container's visible window —
                // bounds intersected with ancestor clips, carried on the
                // ScrollContainerInfo (emitted every frame, including when
                // the subtree was skipped). Group clip rects can't serve
                // here: for cached containers they are the overscan-expanded
                // coverage window, not the visible one.
                let info = scroll_containers.iter().find(|sc| sc.key == *key);

                if let Some(info) = info {
                    let [cx, cy, cw, ch] = info.clip;
                    let px = cx * scale;
                    let py = cy * scale;
                    let pw = cw * scale;
                    let ph = ch * scale;

                    // The source window comes from the *entry's* recorded
                    // state — canonical offset and coverage — not this
                    // frame's geometry: on blit-served frames the current
                    // offset differs from the canonical one, and the moving
                    // source rect is exactly how scrolling is served without
                    // re-rendering. Freshly rendered frames have a zero
                    // delta and reproduce the plain texture-space crop.
                    let src = entry.blit_source_window(
                        info.offset,
                        [px, py, pw, ph],
                        (info.bounds[0], info.bounds[1]),
                        scale,
                    );

                    resources.blit_pipeline.encode_positioned(
                        encoder,
                        device,
                        &crate::backend::pipelines::BlitPositionedParams {
                            // The RTT rendered over a transparent clear, so
                            // its antialiased fringes hold premultiplied
                            // color; blitting them as straight alpha weights
                            // the fringe by alpha twice and darkens it
                            // against the scene. Un-premultiply in the blit
                            // so cached content composites exactly like a
                            // direct render.
                            source_premultiplied: true,
                            source: &rtt.view,
                            target: scene_view,
                            source_rect: [
                                src[0] / rtt.width as f32,
                                src[1] / rtt.height as f32,
                                src[2] / rtt.width as f32,
                                src[3] / rtt.height as f32,
                            ],
                            dest_rect: [px, py, pw, ph],
                            viewport_size: [width as f32, height as f32],
                            opacity: 1.0,
                            corner_radii: [0.0; 4],
                            clear: false,
                        },
                    );
                }
            }
        }
        Ok(())
    }

    /// Renders clipped quad groups with scissor rect and stencil shape support.
    ///
    /// Each [`ClippedQuadGroup`](crate::ClippedQuadGroup) is rendered with its clip state:
    /// - Groups with only `clip_rect` use hardware scissor (fast path)
    /// - Groups with `clip_shapes` use stencil buffer clipping (arbitrary shapes)
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for GPU commands
    /// * `target` - Target texture view to render to
    /// * `groups` - Clipped quad groups from [`ViewTree::generate_clipped_quads`](crate::ViewTree::generate_clipped_quads)
    /// * `clear_color` - Optional color to clear the target with
    /// * `time` - Animation time for shader effects
    /// * `quiescent` - True if no per-frame update (springs, state flips,
    ///   ripples, continuous/presence animations, scroll motion) was active
    ///   this frame — i.e. `!ViewTree::should_bypass_content_caches(..)`.
    ///   Content-layer RTTs rendered this frame are only eligible for reuse
    ///   when quiescent; in-motion renders are one-frame snapshots.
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
        textures: Option<&crate::backend::textures::TextureManager>,
        rebuild_counter: u64,
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        fade_composites: &[FadeComposite],
        screen_composites: &[ScreenComposite],
        quiescent: bool,
    ) -> Result<(), CompositorError> {
        let _span = tracing::trace_span!("Compositor::render_clipped_quads", groups = groups.len())
            .entered();

        // Start frame capture tracker
        let total_quads: u32 = groups.iter().map(|g| g.quads.len() as u32).sum();
        let mut tracker =
            crate::compositor::frame_capture::FrameCaptureTracker::new(self.frame_number + 1);
        tracker.add_quads(total_quads);
        #[cfg(feature = "text")]
        tracker.add_text_regions(self.state.queued_text.len() as u32);
        self.frame_tracker = Some(tracker);
        use crate::api::{Quad, Style};
        use crate::backend::pipelines::StencilMode;
        use crate::backend::render_targets::DepthStencilMode;

        // Advance LRU clock and perform deferred atlas/buffer growth before any text work
        #[cfg(feature = "text")]
        {
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            if let Some(ref mut resources) = self.resources {
                let mut atlas_grew = false;
                if let Some(ref mut atlas) = resources.glyph_atlas {
                    atlas_grew |= atlas.begin_frame(self.frame_number, &device, &queue);
                }
                #[cfg(feature = "text-sdf")]
                if let Some(ref mut sdf_atlas) = resources.sdf_atlas {
                    atlas_grew |= sdf_atlas.begin_frame(self.frame_number, &device, &queue);
                }
                if atlas_grew {
                    Self::clear_text_bind_group_caches(resources);
                }
                Self::grow_text_buffers_if_needed(&mut self.state, resources, &device);
            }
        }
        self.frame_number += 1;

        // Begin the frame's registry/cursor lifecycle if no RTT prep pass
        // (fade flattening) already did, then mark the frame consumed so the
        // next one prepares afresh. The two statements stay adjacent: the
        // flag must reset even if rendering below errors out.
        self.prepare_frame_resources();
        self.state.frame_resources_prepared = false;

        // Check if any group uses shape clipping or alpha masks
        let needs_stencil = groups.iter().any(|g| !g.clip_shapes.is_empty());
        let needs_alpha_mask = groups.iter().any(|g| g.alpha_mask.is_some());
        let needs_filter = groups.iter().any(|g| g.filter.is_some());

        // Overlay and screen-transition phase counts, from group metadata.
        // Groups with no content produce no `ClippedGroupRange` (they are
        // skipped below), so count only groups that will actually render —
        // keeping these equal to what the range-building loop emits.
        let num_overlays = groups
            .iter()
            .filter(|g| !g.quads.is_empty() || g.filter.is_some())
            .filter_map(|g| g.overlay_index)
            .map(|i| i + 1)
            .max()
            .unwrap_or(0);
        // Screen layers are the exception to counting from groups alone: a
        // screen composites whether or not it owns quads (a text-only screen,
        // or one whose only quads were lifted into the shared-element phase),
        // and the screen loop indexes the text plan by `composite.layer`. So
        // the count is the union — every layer that will composite, plus any
        // layer the groups name.
        let num_screen_layers = groups
            .iter()
            .filter(|g| !g.quads.is_empty() || g.filter.is_some())
            .filter_map(|g| g.screen_layer)
            .chain(screen_composites.iter().map(|c| c.layer))
            .map(|l| l as usize + 1)
            .max()
            .unwrap_or(0);
        // All shared-element morphs render in one dedicated phase between the
        // screen layers and the overlays; 0 or 1 phases total.
        let has_shared_phase = groups
            .iter()
            .filter(|g| !g.quads.is_empty() || g.filter.is_some())
            .any(|g| g.shared_element);
        let num_shared_phases = usize::from(has_shared_phase);

        // Z-band cuts, per phase: the text z values some quad in the same
        // phase rises above. Each cut splits its phase so text renders at its
        // z position among the quads (quad band k → text band k → quad band
        // k + 1) — how a lifted quad or filter layer paints *over* lower-z
        // text. All empty in the common case of nothing lifted above text:
        // every phase keeps the exact structure this path always had.
        let container_z: Vec<f32> = scroll_containers.iter().map(|sc| sc.z).collect();
        #[cfg(feature = "text")]
        let phase_cuts = compute_phase_cuts(
            &self.state.queued_text,
            groups,
            &container_z,
            num_screen_layers,
            has_shared_phase,
            num_overlays,
        );
        #[cfg(not(feature = "text"))]
        let phase_cuts = PhaseCuts {
            main: super::z_band::compute_cuts(
                container_z.iter().copied(),
                groups
                    .iter()
                    .filter(|g| super::clip_planning::is_main_phase_group(g))
                    .flat_map(|g| g.quads.iter().map(|q| q.position[2])),
            ),
            screen: Vec::new(),
            shared: Vec::new(),
            overlay: Vec::new(),
            scroll: std::collections::HashMap::new(),
        };
        let num_main_bands = phase_cuts.main.len() + 1;

        // Pre-convert all Quads to QuadInstances (registers materials)
        let mut converted_groups: Vec<(
            Option<[f32; 4]>,
            Vec<crate::layout::ClipRegion>,
            Option<crate::layout::AlphaMaskRegion>,
            Option<usize>,
            Option<u8>,
            bool,
            Vec<crate::backend::buffers::QuadInstance>,
            Option<String>,
            Option<crate::layout::FilterRegion>,
            Option<u64>,
            Option<crate::layout::IsolatedLayer>,
        )> = Vec::with_capacity(groups.len());
        for group in groups {
            let mut instances = self.convert_quads(&group.quads);

            // Set per-instance clip_rect for fragment-shader clipping.
            // This replaces hardware scissor rects which depend on knowing
            // the actual render target size (unreliable on macOS during resize).
            //
            // Alpha-mask and filter groups use the sentinel (no clipping):
            // the alpha-mask RTT path applies its own scissor rects, and the
            // filter arm renders the subtree unclipped and applies the
            // inherited ancestor clip at the composite ("filter first,
            // ancestor clip second"). Screen-space clips would otherwise work
            // in those RTTs too — the shader maps clip_position back to
            // content space via viewport_offset before testing.
            let scale = self.state.scale_factor;
            let phys_clip = if group.alpha_mask.is_some()
                || group.filter.is_some()
                || group.isolated_layer.is_some()
            {
                [0.0, 0.0, 100_000.0, 100_000.0]
            } else {
                match group.clip_rect {
                    Some([x, y, w, h]) => [x * scale, y * scale, w * scale, h * scale],
                    None => [0.0, 0.0, 100_000.0, 100_000.0],
                }
            };
            for inst in &mut instances {
                inst.clip_rect = phys_clip;
            }

            // A group whose quads straddle one of its phase's z-band cuts is
            // split into one group per band so text can interleave between
            // the pieces. Isolation groups (filter / alpha-mask) composite
            // atomically at their stacking position and are never split.
            let cuts = phase_cuts.for_group(
                group.overlay_index,
                group.screen_layer,
                group.shared_element,
                group.scroll_container_key.as_deref(),
            );
            let bandable = !cuts.is_empty()
                && group.filter.is_none()
                && group.alpha_mask.is_none()
                && group.isolated_layer.is_none();
            let straddles_cut = bandable
                && instances.windows(2).any(|w| {
                    super::z_band::band_of(cuts, w[0].position[2])
                        != super::z_band::band_of(cuts, w[1].position[2])
                });

            if straddles_cut {
                // Bucket by band, preserving relative order within each band
                // (instances arrive z-ascending from the scene walk, so this
                // is a split into contiguous runs; for unsorted callers it is
                // a stable partition — band order *is* the fix's contract).
                let mut buckets: std::collections::BTreeMap<
                    u32,
                    Vec<crate::backend::buffers::QuadInstance>,
                > = std::collections::BTreeMap::new();
                for inst in instances {
                    buckets
                        .entry(super::z_band::band_of(cuts, inst.position[2]))
                        .or_default()
                        .push(inst);
                }
                for (_band, band_instances) in buckets {
                    converted_groups.push((
                        group.clip_rect,
                        group.clip_shapes.clone(),
                        group.alpha_mask.clone(),
                        group.overlay_index,
                        group.screen_layer,
                        group.shared_element,
                        band_instances,
                        group.scroll_container_key.clone(),
                        group.filter.clone(),
                        layer_filter_cache_key(group, scale),
                        group.isolated_layer.clone(),
                    ));
                }
            } else {
                converted_groups.push((
                    group.clip_rect,
                    group.clip_shapes.clone(),
                    group.alpha_mask.clone(),
                    group.overlay_index,
                    group.screen_layer,
                    group.shared_element,
                    instances,
                    group.scroll_container_key.clone(),
                    group.filter.clone(),
                    layer_filter_cache_key(group, scale),
                    group.isolated_layer.clone(),
                ));
            }
        }

        // Build clip shape quads and convert them too (so materials/polygons are
        // registered). Walk `converted_groups`, not `groups`: the range-building
        // loop below consumes these instances with a per-group cursor, and a
        // z-band split duplicates its group's clip shapes — one stencil write
        // per split piece — so the two walks must see the same group sequence.
        let mut clip_shape_instances: Vec<crate::backend::buffers::QuadInstance> = Vec::new();
        if needs_stencil {
            for (_, clip_shapes, ..) in &converted_groups {
                for region in clip_shapes {
                    let clip_quad = Quad {
                        position: [region.bounds[0], region.bounds[1], 0.5],
                        size: [region.bounds[2], region.bounds[3]],
                        style: Style::new()
                            .background(Color::WHITE)
                            .corner_radii(region.corner_radii)
                            .shape(region.shape),
                        render_layer: Default::default(),
                        camera: None,
                    };
                    let insts = self.convert_quads(&[clip_quad]);
                    clip_shape_instances.extend(insts);
                }
            }
        }

        // Sync materials, gradients, and polygons to GPU (registered during convert_quads)
        // Note: style sync is deferred until after quad upload populates the style buffer
        {
            let device = self
                .state
                .stored_device
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            if let Some(resources) = self.resources.as_mut() {
                let mat_sync = resources
                    .materials
                    .sync(device, queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                let grad_sync = resources
                    .gradients
                    .sync(device, queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                let poly_sync = resources
                    .polygons
                    .sync(device, queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                if mat_sync.needs_bind_group_rebuild()
                    || grad_sync.needs_bind_group_rebuild()
                    || poly_sync.needs_bind_group_rebuild()
                {
                    resources.materials_gradients_bind_group = resources
                        .sdf_pipeline
                        .create_materials_gradients_bind_group(
                            device,
                            resources.materials.gpu_buffer(),
                            resources.gradients.gpu_buffer(),
                            resources.polygons.gpu_buffer(),
                            resources.styles.gpu_buffer(),
                            resources.materials.shadow_gpu_buffer(),
                        );
                }

                // Lazily create stencil pipeline variants
                if needs_stencil {
                    if resources.sdf_stencil_write.is_none() {
                        resources.sdf_stencil_write = Some(
                            resources
                                .sdf_pipeline
                                .create_stencil_variant(device, StencilMode::write(1)),
                        );
                    }
                    if resources.sdf_stencil_test.is_none() {
                        resources.sdf_stencil_test = Some(
                            resources
                                .sdf_pipeline
                                .create_stencil_variant(device, StencilMode::test_equal(1)),
                        );
                    }

                    // Ensure stencil buffer exists at exact physical size
                    // (can't use render_targets.ensure_depth_stencil which uses bucket-rounded dimensions)
                    let (phys_w, phys_h) = self.state.physical_size;
                    let needs_recreate = match &resources.clip_stencil_buffer {
                        Some(ds) => ds.width != phys_w || ds.height != phys_h,
                        None => true,
                    };
                    if needs_recreate
                        && let Ok(buf) = crate::backend::render_targets::DepthStencilBuffer::new(
                            device,
                            phys_w,
                            phys_h,
                            DepthStencilMode::StencilOnly,
                            Some("Clip Shape Stencil Buffer"),
                        )
                    {
                        resources.clip_stencil_buffer = Some(buf);
                    }
                }
            }
        }

        let queue_arc = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = &queue_arc;

        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;
        let needs_scaling = (scale - 1.0).abs() >= 0.001;

        // Render the entire clipped path into a primary scene render target
        // instead of the caller's `target` parameter, then blit scene → target
        // as the final step (see the end of this function).
        //
        // Why a separate target instead of `render_targets.scene`: the
        // auto-backdrop path's scene texture is bucket-rounded for blur sampling
        // and depends on that rounding for its source-UV math. The clipped path
        // needs the *opposite* property — exact dimensions matching the
        // destination — so the final scene→target copy can be a verbatim
        // pixel-for-pixel write. With bucket rounding, content gets uniformly
        // stretched (because the SDF shader's NDC mapping uses physical_size
        // while the GPU viewport defaults to texture size), and the final blit
        // would have to bilinear-sample the stretched content back, softening
        // antialiased edges of masked content by ~1 pixel.
        //
        // The clipped scene target is allocated lazily (first call) and
        // recreated when the physical size changes. Same lifecycle as
        // `clip_stencil_buffer` immediately above.
        {
            let device_ref = self
                .state
                .stored_device
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let format = self
                .state
                .surface_format
                .ok_or(CompositorError::NotInitialized)?;
            let needs_recreate = match &resources.clipped_scene_target {
                Some(rt) => rt.width != width || rt.height != height || rt.format != format,
                None => true,
            };
            if needs_recreate {
                resources.clipped_scene_target =
                    Some(crate::backend::render_targets::RenderTarget::new(
                        device_ref,
                        width,
                        height,
                        format,
                        Some("Clipped Scene Target"),
                    ));
            }
        }
        let scene_view = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?
            .clipped_scene_target
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?
            .view
            .clone();

        // Compute global max_z across all groups for consistent normalization.
        // Queued glyphs participate in the same depth range as quads: text may
        // legitimately sit above every quad in the frame (a label over the top
        // panel), and normalizing against a quad-only max would push its depth
        // past the far plane and silently clip it. The auto-backdrop path folds
        // text into max_z the same way (`SortedRenderData::from_items`).
        let max_z = converted_groups
            .iter()
            .flat_map(|(_, _, _, _, _, _, instances, _, _, _, _)| {
                instances.iter().map(|q| q.position[2])
            })
            .fold(1.0_f32, |acc, z| acc.max(z));
        #[cfg(feature = "text")]
        let max_z = self
            .state
            .queued_text
            .iter()
            .map(|t| t.z_index)
            .fold(max_z, f32::max);

        // Store global max_z so text rendering normalizes z-values against the same
        // range as quads, preventing overlay text from using a disconnected z-scale.
        self.state.current_max_z = Some(max_z);

        // =========================================================================
        // Pre-accumulate ALL instances before any render passes
        // =========================================================================
        self.state.scaled_quad_buffer.clear();

        let mut group_ranges: Vec<ClippedGroupRange> = Vec::with_capacity(converted_groups.len());

        // First, accumulate clip shape instances (stencil write quads)
        let mut clip_shape_offset = 0usize;
        // Consume `converted_groups` by value (its last use): the group
        // metadata is moved into each `ClippedGroupRange` rather than cloned a
        // second time. The earlier stencil and max_z passes borrowed it above.
        for (
            clip_rect,
            clip_shapes,
            alpha_mask,
            overlay_index,
            screen_layer,
            shared_element,
            instances,
            scroll_key,
            filter,
            filter_cache_key,
            isolated_layer,
        ) in converted_groups
        {
            // Skip truly-empty groups — but a filtered group with no quads of its
            // own is not empty: it may carry text routed into its layer RTT (a
            // standalone blurred label), so it still needs a group range for the
            // filter arm to render and composite.
            // …and neither is an isolated layer holding only text (a hero
            // whose flying content is a bare label).
            if instances.is_empty() && filter.is_none() && isolated_layer.is_none() {
                continue;
            }

            let stencil_start = self.state.scaled_quad_buffer.len() as u32;
            let has_stencil = !clip_shapes.is_empty();

            let stencil_count = if has_stencil {
                // Add clip shape instances for stencil write
                for _ in clip_shapes {
                    if clip_shape_offset < clip_shape_instances.len() {
                        let q = &clip_shape_instances[clip_shape_offset];
                        let mut scaled = if needs_scaling { q.scaled(scale) } else { *q };
                        scaled.position[2] = 0.5;
                        self.state.scaled_quad_buffer.push(scaled);
                        clip_shape_offset += 1;
                    }
                }
                self.state.scaled_quad_buffer.len() as u32 - stencil_start
            } else {
                0
            };

            // Walk instances (already z-sorted by view_tree_scene.rs) and build
            // strata, splitting at backdrop-quad z-boundaries. Each backdrop
            // quad creates a boundary: the content before it closes into a
            // stratum (which gets the backdrop's region), and the backdrop
            // quad starts the next stratum (so its SDF draws on top of the
            // composite). Multiple backdrops at the same z merge into one
            // boundary. The boundary math lives in `compute_stratum_boundaries`;
            // here we classify each quad (pass 1), compute the boundaries, then
            // build the regions each stratum references (pass 2).
            let group_start = self.state.scaled_quad_buffer.len() as u32;

            let resources_ref = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;

            // Pass 1: classify each quad, z-normalize, and push it to the
            // shared buffer. `infos` is index-parallel to `instances`.
            let mut infos: Vec<QuadBackdropInfo> = Vec::with_capacity(instances.len());
            for q in instances.iter() {
                let mut scaled = if needs_scaling { q.scaled(scale) } else { *q };
                scaled.position[2] = if max_z > 0.0 {
                    (q.position[2] / max_z) * 0.999 + 0.0005
                } else {
                    0.5
                };

                let is_backdrop =
                    scaled.needs_composite_pass(resources_ref.materials.get(scaled.material_id));

                infos.push(QuadBackdropInfo {
                    is_backdrop,
                    original_z: q.position[2],
                });
                self.state.scaled_quad_buffer.push(scaled);
            }

            // Pass 2: build each stratum's regions from its source quads and
            // lift the local boundary offsets into global buffer positions.
            // Regions are built from the un-scaled quads — see
            // `build_backdrop_region` for why.
            let raw_strata = compute_stratum_boundaries(&infos);
            let mut strata = Vec::<Stratum>::with_capacity(raw_strata.len());
            for raw in raw_strata {
                let backdrop_regions = raw
                    .region_sources
                    .iter()
                    .filter_map(|&idx| instances.get(idx as usize))
                    .map(|q| {
                        build_backdrop_region(
                            q,
                            resources_ref.materials.get(q.material_id),
                            self.state.backdrop_config,
                        )
                    })
                    .collect();
                strata.push(Stratum {
                    start: group_start + raw.start,
                    count: raw.count,
                    backdrop_regions,
                    region_indices: Vec::new(),
                });
            }

            // The group's z-band within its phase. Split plain groups are
            // single-band by construction; isolation groups take their
            // minimum content z (they composite atomically at their stacking
            // position). A quad-less filter group (a standalone blurred
            // label) has no content z of its own and stays in band 0, where
            // the unbanded renderer drew it.
            let z_band = {
                let cuts = phase_cuts.for_group(
                    overlay_index,
                    screen_layer,
                    shared_element,
                    scroll_key.as_deref(),
                );
                let min_z = instances
                    .iter()
                    .map(|q| q.position[2])
                    .fold(f32::INFINITY, f32::min);
                if !cuts.is_empty() && min_z.is_finite() {
                    super::z_band::band_of(cuts, min_z)
                } else {
                    0
                }
            };

            // A layer that blurs what lies behind it depends on the scene as
            // well as its own content, which the cache key fingerprints alone;
            // a hit would replay a stale backdrop. Such layers re-render every
            // frame, like every other backdrop surface.
            let has_backdrop = strata.iter().any(|s| !s.backdrop_regions.is_empty());
            let filter_cache_key = if has_backdrop { None } else { filter_cache_key };

            group_ranges.push(ClippedGroupRange {
                clip_rect,
                has_stencil,
                has_alpha_mask: alpha_mask.is_some(),
                alpha_mask,
                filter,
                filter_cache_key,
                stencil_start,
                stencil_count,
                strata,
                overlay_index,
                screen_layer,
                shared_element,
                isolated_layer,
                scroll_container_key: scroll_key,
                z_band,
                // Filled by the filtered-text phase below (matched to this group
                // by filter identity); empty for non-filtered groups.
                #[cfg(feature = "text")]
                filter_text_plain: Vec::new(),
                #[cfg(feature = "text")]
                filter_text_styled: Vec::new(),
                #[cfg(feature = "text")]
                filter_text_sdf: Vec::new(),
                // Filled by the isolated-layer text phase below, matched to
                // this group by layer identity.
                #[cfg(feature = "text")]
                layer_text_plain: Vec::new(),
                #[cfg(feature = "text")]
                layer_text_styled: Vec::new(),
                #[cfg(feature = "text")]
                layer_text_sdf: Vec::new(),
            });
        }

        // Every layer of one sum must render in the same band. The bands are
        // drawn in separate passes over `group_ranges`, and the accumulation
        // buffer a sum blends into lives inside one such pass — layers split
        // across bands would each composite alone, silently degrading the sum
        // back to source-over. Their z values genuinely differ (a morph
        // stacks `to` beneath `from`), so a text cut between them is possible;
        // the sum composites atomically anyway, so the whole of it belongs at
        // its lowest layer's band.
        {
            let mut band_of_sum: std::collections::HashMap<u64, u32> =
                std::collections::HashMap::new();
            for gr in &group_ranges {
                if let Some(layer) = gr.isolated_layer.as_ref() {
                    band_of_sum
                        .entry(layer.sum)
                        .and_modify(|b| *b = (*b).min(gr.z_band))
                        .or_insert(gr.z_band);
                }
            }
            for gr in &mut group_ranges {
                if let Some(band) = gr
                    .isolated_layer
                    .as_ref()
                    .and_then(|layer| band_of_sum.get(&layer.sum))
                {
                    gr.z_band = *band;
                }
            }
        }

        // Generate edit decoration quads (caret, selection) from queued text.
        // These must render AFTER text (so the caret appears on top), so they
        // are appended to scaled_quad_buffer but tracked separately from
        // group_ranges. They'll be drawn in a dedicated pass after the text phase.
        let edit_quad_start: u32;
        let edit_quad_count: u32;
        #[cfg(feature = "text")]
        {
            let text_items = std::mem::take(&mut self.state.queued_text);
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let edit_quads =
                crate::compositor::render::text_helpers::generate_edit_decoration_quads(
                    &mut self.state,
                    resources,
                    &text_items,
                );
            self.state.queued_text = text_items;
            // Update max_z to include edit decoration z-values so normalization
            // keeps them within [0, 1] NDC range. Edit quads use text.z + epsilon
            // which may exceed the max_z computed from converted_groups alone.
            let max_z = edit_quads
                .iter()
                .map(|q| q.position[2])
                .fold(max_z, f32::max);
            self.state.current_max_z = Some(max_z);

            edit_quad_start = self.state.scaled_quad_buffer.len() as u32;
            for q in &edit_quads {
                let mut scaled = if needs_scaling { q.scaled(scale) } else { *q };
                scaled.position[2] = if max_z > 0.0 {
                    (q.position[2] / max_z) * 0.999 + 0.0005
                } else {
                    0.5
                };
                self.state.scaled_quad_buffer.push(scaled);
            }
            edit_quad_count = self.state.scaled_quad_buffer.len() as u32 - edit_quad_start;
        }
        #[cfg(not(feature = "text"))]
        {
            edit_quad_start = 0;
            edit_quad_count = 0;
        }

        // Convert QuadInstances to CompactInstances + populate style buffer
        {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            self.state.compact_instance_buffer.clear();
            self.state
                .compact_instance_buffer
                .extend(self.state.scaled_quad_buffer.iter().map(|q| {
                    let style = crate::backend::buffers::InstanceStyle::from_quad(q);
                    let style_id = resources.styles.add_or_get(style);
                    crate::backend::buffers::CompactInstance::from_quad(q, style_id)
                }));
        }

        // Upload compact instances and sync styles to GPU
        {
            let device = self
                .state
                .stored_device
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            if !self.state.compact_instance_buffer.is_empty() {
                trace_quad_upload(
                    &self.state.scaled_quad_buffer,
                    group_ranges.len() as u32,
                    "background",
                );
                // `upload` auto-grows to fit a high instance count (e.g. when an
                // overlay opens and the compact buffer briefly exceeds the
                // previous high-water mark). Reallocation is safe to ignore:
                // background_buffer is bound via `.slice()` fresh each frame.
                resources.background_buffer.upload(
                    device,
                    queue,
                    &self.state.compact_instance_buffer,
                );
            }

            // Sync styles to GPU after quad upload populated them
            let style_sync = resources
                .styles
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            if style_sync.needs_bind_group_rebuild() {
                resources.materials_gradients_bind_group = resources
                    .sdf_pipeline
                    .create_materials_gradients_bind_group(
                        device,
                        resources.materials.gpu_buffer(),
                        resources.gradients.gpu_buffer(),
                        resources.polygons.gpu_buffer(),
                        resources.styles.gpu_buffer(),
                        resources.materials.shadow_gpu_buffer(),
                    );
            }
        }

        // Prepare frame uniforms
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let frame_uniforms = SdfFrameUniforms::without_cursor([width as f32, height as f32], time)
            .with_blend_space(self.blend_space())
            .with_debug_mode(self.state.debug_mode)
            .with_scale(self.state.scale_factor);
        let frame_uniforms_offset = resources
            .sdf_pipeline
            .write_frame_uniforms(queue, &frame_uniforms);

        // =========================================================================
        // Scroll content-layer RTT geometry
        // =========================================================================
        // Each cached scroll container renders into a texture sized to its
        // *clip rect* (not the window), positioned via the frame uniforms'
        // viewport_offset. The texture origin snaps to whole physical pixels
        // so RTT texels stay aligned with window texels — the Phase 0c blit
        // then resamples exactly as the old full-window texture did, keeping
        // fractional-DPI clip rects pixel-identical.
        //
        // key → (texture origin in physical px, texture size in px).
        let scroll_rtt_geometry: std::collections::HashMap<String, ([f32; 2], (u32, u32))> = {
            let mut geometry = std::collections::HashMap::new();
            for sc in scroll_containers {
                // The texture covers the *coverage window*: the clip rect
                // grown by the overscan margins on each side.
                let [cx, cy, cw, ch] = sc.bounds;
                let [ml, mt, mr, mb] = sc.overscan;
                let (ex, ey) = (cx - ml, cy - mt);
                let (ew, eh) = (cw + ml + mr, ch + mt + mb);
                let ox = (ex * scale).floor();
                let oy = (ey * scale).floor();
                let tw = (((ex + ew) * scale).ceil() - ox).max(1.0) as u32;
                let th = (((ey + eh) * scale).ceil() - oy).max(1.0) as u32;
                geometry.insert(sc.key.clone(), ([ox, oy], (tw, th)));
            }
            geometry
        };

        // Each screen of a transition renders into a target covering its
        // laid-out extent, in the screen's own coordinates. Physical-pixel
        // aligned like the scroll geometry above, so target texels stay
        // aligned with window texels through the composite.
        let screen_rtt_geometry: std::collections::HashMap<u8, ([f32; 2], (u32, u32))> =
            screen_composites
                .iter()
                .map(|sc| {
                    let ox = (sc.bounds[0] * scale).floor();
                    let oy = (sc.bounds[1] * scale).floor();
                    let tw = (((sc.bounds[0] + sc.bounds[2]) * scale).ceil() - ox).max(1.0) as u32;
                    let th = (((sc.bounds[1] + sc.bounds[3]) * scale).ceil() - oy).max(1.0) as u32;
                    (sc.layer, ([ox, oy], (tw, th)))
                })
                .collect();

        // Which screens already have a rendered image. Decided once, here,
        // because two things downstream must agree about it: the backdrop
        // region budget just below, and the render loop much further down. A
        // screen serving from cache runs no passes, so its backdrop regions
        // must not reserve capacity that a live region is then truncated for.
        let screen_snapshot_hits: std::collections::HashMap<
            u8,
            std::sync::Arc<crate::compositor::resources::ViewTreeTarget>,
        > = screen_composites
            .iter()
            .filter(|composite| composite.cacheable)
            .filter_map(|composite| {
                let (_, physical_size) = screen_rtt_geometry.get(&composite.layer).copied()?;
                let key = crate::compositor::screen_snapshot::SnapshotKey {
                    content: composite.content_key,
                    physical_size,
                };
                let target = self.screen_snapshots.get(composite.layer, key)?;
                Some((composite.layer, std::sync::Arc::clone(target)))
            })
            .collect();
        for gr in &mut group_ranges {
            if let Some(layer) = gr.screen_layer
                && screen_snapshot_hits.contains_key(&layer)
            {
                for stratum in &mut gr.strata {
                    stratum.backdrop_regions.clear();
                }
            }
        }

        // Backdrop regions inside a subtree that renders into its own target
        // blur and composite within that target, whose space is the subtree's
        // own — shift them from window space into it up front, so the uniform
        // prep below, the blur source UVs, and the composite geometry all
        // agree.
        for gr in &mut group_ranges {
            let origin = gr
                .scroll_container_key
                .as_deref()
                .and_then(|k| scroll_rtt_geometry.get(k))
                .or_else(|| {
                    gr.screen_layer
                        .and_then(|layer| screen_rtt_geometry.get(&layer))
                })
                .map(|(origin, _)| *origin);
            if let Some([ox, oy]) = origin {
                for stratum in &mut gr.strata {
                    for region in &mut stratum.backdrop_regions {
                        region.rect[0] -= ox / scale;
                        region.rect[1] -= oy / scale;
                    }
                }
            }
        }

        // =========================================================================
        // Upfront backdrop uniform preparation — one call per frame
        // =========================================================================
        // Collect all backdrop regions across all group_ranges / strata in
        // document order, build MaterialUniforms for each, and call
        // prepare_region_uniforms exactly once. The returned RegionIndex values
        // are distributed back to the strata in the same order.
        //
        // Why upfront: prepare_region_uniforms resets the dynamic uniform buffer
        // on every call (queue.write_buffer is immediate but render passes are
        // deferred). Calling it more than once per frame would invalidate earlier
        // sub-passes' indices.
        // Fit the blur pool to this frame's regions before their placement is
        // baked into the material uniforms below.
        {
            let frame_regions: Vec<_> = group_ranges
                .iter()
                .flat_map(|gr| gr.strata.iter())
                .flat_map(|s| s.backdrop_regions.iter().cloned())
                .collect();
            if !frame_regions.is_empty()
                && let Some(device) = self.state.stored_device.clone()
                && let Some(resources) = self.resources.as_mut()
                && crate::compositor::render::backdrop_subpass::prepare_pool_for_regions(
                    resources,
                    &device,
                    &frame_regions,
                    self.state.backdrop_config.capture_scale,
                    self.state.physical_size,
                )
            {
                self.state.blur_cache.clear();
            }
        }

        // Count total backdrop regions before borrowing resources.
        let requested_backdrop_regions: usize = group_ranges
            .iter()
            .flat_map(|gr| gr.strata.iter())
            .map(|s| s.backdrop_regions.len())
            .sum();

        // Trim the region list down to what this frame can blur. Dropping the
        // tail — rather than failing the frame — leaves those quads untouched:
        // `compute_stratum_boundaries` renders a backdrop quad's own SDF in the
        // stratum *after* its composite, so a dropped region keeps its shape,
        // border, and surface lighting and loses only the blur. The strata are
        // in document order, so the trim falls on the topmost regions.
        let region_capacity = self
            .resources
            .as_ref()
            .map_or(0, |r| r.backdrop_region_capacity());
        let total_backdrop_regions = self
            .state
            .budget_backdrop_regions(requested_backdrop_regions, region_capacity);

        if total_backdrop_regions < requested_backdrop_regions {
            let mut remaining = total_backdrop_regions;
            for stratum in group_ranges.iter_mut().flat_map(|gr| gr.strata.iter_mut()) {
                let keep = stratum.backdrop_regions.len().min(remaining);
                stratum.backdrop_regions.truncate(keep);
                remaining -= keep;
            }
        }

        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            if let Some(ref material_pipeline) = resources.material_pipeline
                && let Ok(placement) =
                    crate::compositor::render::backdrop_subpass::slot_placement(resources, scale)
                && total_backdrop_regions > 0
            {
                let (source_w, source_h) = self.state.physical_size;

                let uniforms: Vec<_> = group_ranges.iter()
                        .flat_map(|gr| {
                            // Regions inside a scroll or screen subtree were
                            // shifted into that subtree's target space above;
                            // their source is that target, so UV/scissor math
                            // must use its dimensions, and anything compositing
                            // into a further offscreen layer must be placed
                            // relative to its origin.
                            let layer_geometry = gr
                                .scroll_container_key
                                .as_deref()
                                .and_then(|k| scroll_rtt_geometry.get(k))
                                .or_else(|| {
                                    gr.screen_layer
                                        .and_then(|layer| screen_rtt_geometry.get(&layer))
                                })
                                .copied();
                            let group_source_dims = layer_geometry
                                .map(|(_, dims)| dims)
                                .unwrap_or((source_w, source_h));
                            let blend_space = self.blend_space();
                            // Regions compositing into an offscreen layer take
                            // its pixel space — the transform that layer's
                            // sub-pass target carries. A filtered group's
                            // regions composite into its layer RTT even when an
                            // ancestor alpha mask is inherited: the filter arm
                            // applies that clip at the composite, after the
                            // chain. Inside a scroll or screen subtree the
                            // filter arm drops backdrops (it has no blur
                            // sub-pass yet), while an alpha mask's pool
                            // texture is placed in the subtree's space,
                            // exactly as its masked blit is.
                            let rtt_transform = match (&gr.filter, &gr.alpha_mask, layer_geometry) {
                                (Some(filter), _, None) => Some(
                                    crate::compositor::render::backdrop_subpass::RttCoordinateTransform::filter_layer(filter, scale),
                                ),
                                (Some(_), _, Some(_)) => None,
                                (None, Some(mask), None) => Some(
                                    crate::compositor::render::backdrop_subpass::RttCoordinateTransform::alpha_mask_pool(mask.bounds, scale),
                                ),
                                (None, Some(mask), Some((layer_origin, _))) => Some(
                                    crate::compositor::render::backdrop_subpass::RttCoordinateTransform::alpha_mask_pool(mask.bounds, scale)
                                        .in_layer_space(layer_origin),
                                ),
                                (None, None, _) => None,
                            };
                            gr.strata.iter()
                                .flat_map(|s| s.backdrop_regions.iter())
                                .map(move |region| {
                                    crate::compositor::render::backdrop_subpass::build_material_uniforms(
                                        region, scale, group_source_dims, time,
                                        rtt_transform.as_ref(),
                                        placement,
                                        blend_space,
                                    )
                                })
                        })
                        .collect();

                // The trim above already fit `uniforms` to the pipeline's slots,
                // so this cannot exceed capacity; a residual error still yields
                // an unblurred frame rather than an aborted one.
                let indices = material_pipeline
                    .prepare_region_uniforms(queue, &uniforms)
                    .unwrap_or_else(|e| {
                        tracing::warn!(
                            requested = e.requested,
                            capacity = e.capacity,
                            "Backdrop region uniforms exceeded pipeline capacity after budgeting — \
                             rendering this frame without backdrop blur"
                        );
                        Vec::new()
                    });

                // Distribute indices back to strata in the same order.
                let mut idx_iter = indices.into_iter();
                for stratum in group_ranges.iter_mut().flat_map(|gr| gr.strata.iter_mut()) {
                    let n = stratum.backdrop_regions.len();
                    stratum.region_indices = idx_iter.by_ref().take(n).collect();
                }
            }
        }

        // A region with no prepared uniform slot has no composite to run — the
        // budget trimmed it, or this compositor has no material pipeline at all.
        // Drop those regions so the backdrop sub-pass never sees a regions /
        // indices length mismatch (which it reports as a failed frame).
        for stratum in group_ranges.iter_mut().flat_map(|gr| gr.strata.iter_mut()) {
            stratum
                .backdrop_regions
                .truncate(stratum.region_indices.len());
        }

        // Create render pass with optional clear. Clear values are
        // linear-light at the API; the blend space decides what the pass must
        // write (a gamma target stores raw bytes, so dark clears need
        // encoding here).
        let load_op = match clear_color {
            Some(color) => wgpu::LoadOp::Clear(self.blend_space().clear_color(wgpu::Color {
                r: color.r as f64,
                g: color.g as f64,
                b: color.b as f64,
                a: color.a as f64,
            })),
            None => wgpu::LoadOp::Load,
        };

        // =========================================================================
        // Phased rendering:
        //   main band 0 → text band 0 → main band 1 → text band 1 → … →
        //   screen layer 0 → its text → … → overlay 0 → its text → …
        //
        // The non-clipped path interleaves quads and text by z-index via
        // SortedRenderData. The clipped path can't do that (needs per-group
        // scissor/stencil state), so we render in explicit phases to achieve
        // the same visual ordering. Within the main tree, z-band cuts (see
        // `z_band`) split the phase wherever a quad rises above a text z, so
        // lifted quads and filter layers paint over the text beneath them;
        // with no cuts the main tree is the classic single quads-then-text
        // pair. Each overlay's quads must occlude all previously-rendered
        // text, and each overlay's text renders on top of that overlay's
        // quads.
        //
        // Text instances are pre-accumulated into a single buffer and uploaded
        // once to avoid wgpu's staged write clobbering (multiple queue.write_buffer
        // calls to the same offset before submit would cause only the last write
        // to be visible to all render passes). Each phase draws its own sub-range.
        // =========================================================================

        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        // Build the frame's text plan: partition queued text between phases,
        // accumulate glyph instances into the shared buffers, and upload them
        // once. Without the `text` feature the plan is empty and the phase
        // loops below run their quad passes unchanged.
        #[cfg(feature = "text")]
        let text_plan = self.accumulate_clipped_text(
            &queue_arc,
            scale,
            num_screen_layers,
            has_shared_phase,
            num_overlays,
            &phase_cuts,
            &mut group_ranges,
        )?;
        #[cfg(not(feature = "text"))]
        let text_plan =
            ClippedTextPlan::empty(1 + num_screen_layers + num_shared_phases + num_overlays);

        // =====================================================================
        // EXECUTE: Interleaved quad passes and text draw calls
        // =====================================================================

        // Collect scroll container keys from three sources:
        // 1. Quad groups with scroll_container_key (fresh content with background quads)
        // 2. scroll_containers from scene generation (always populated, even for
        //    text-only containers that have no background quads)
        // 3. Content layer cache (containers whose subtrees were skipped)
        //
        // Sorted by bounds area descending so outer (larger) containers are
        // rendered and blitted first. Inner containers blit on top, preventing
        // an outer container's opaque background from covering inner content.
        // Without deterministic ordering, HashSet iteration randomness causes
        // nested scroll containers to flicker.
        let scroll_keys: Vec<String> = {
            let mut keys: std::collections::HashSet<String> = group_ranges
                .iter()
                .filter_map(|gr| gr.scroll_container_key.clone())
                .collect();
            for sc in scroll_containers {
                keys.insert(sc.key.clone());
            }
            keys.extend(self.content_layer_cache.valid_keys(rebuild_counter));
            let mut sorted: Vec<String> = keys.into_iter().collect();
            sorted.sort_by(|a, b| {
                let area = |key: &str| -> f32 {
                    scroll_containers
                        .iter()
                        .find(|sc| sc.key == key)
                        .map(|sc| sc.bounds[2] * sc.bounds[3])
                        .unwrap_or(0.0)
                };
                area(b)
                    .partial_cmp(&area(a))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            sorted
        };

        // Allocate scroll container RTT targets up front. The actual rendering
        // happens AFTER the main tree (Phase 0b below) so that scroll-internal
        // backdrop quads can sample scene_tex with the main tree already drawn.
        // Allocation here is just texture acquisition — no GPU work yet.
        //
        // A scroll container has fresh content if it has fresh quad groups in
        // group_ranges OR fresh text in text_plan.scroll. Text-only containers
        // (e.g. label-heavy scroll views with no background quads) must also
        // trigger RTT rendering. If neither exists, the subtree was skipped and
        // the existing cached RTT is used as-is.
        let surface_format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        let mut scroll_rtt_targets: Vec<(
            String,
            std::sync::Arc<crate::compositor::resources::ViewTreeTarget>,
            [f32; 2],
        )> = Vec::new();
        for key in &scroll_keys {
            let has_fresh_quads = group_ranges
                .iter()
                .any(|gr| gr.scroll_container_key.as_deref() == Some(key.as_str()));
            let has_fresh_text = text_plan.scroll.iter().any(|(k, _)| k == key);

            if has_fresh_quads || has_fresh_text {
                // Container-sized target: the texture covers exactly the
                // container's clip rect (see `scroll_rtt_geometry`); content
                // renders into it via viewport_offset. Fall back to the full
                // window when no geometry exists for the key this frame.
                let (origin, (tex_w, tex_h)) = scroll_rtt_geometry
                    .get(key.as_str())
                    .copied()
                    .unwrap_or(([0.0, 0.0], (width, height)));
                // Reuse the existing target texture when its size still
                // matches (avoids allocation churn during animations); a
                // resized container gets a fresh texture.
                let target = self
                    .content_layer_cache
                    .get(key)
                    .and_then(|entry| entry.target.clone())
                    .filter(|t| t.width == tex_w && t.height == tex_h)
                    .unwrap_or_else(|| {
                        std::sync::Arc::new(crate::compositor::resources::ViewTreeTarget::new(
                            &device,
                            surface_format,
                            tex_w,
                            tex_h,
                        ))
                    });
                scroll_rtt_targets.push((key.clone(), target, origin));
            }
            // No fresh content: subtree was skipped, cached RTT is still valid
        }

        // Log text cache stats for this frame (after all text accumulation, before rendering)
        #[cfg(feature = "text")]
        {
            let cache_stats = self.state.text_instance_cache.frame_stats();
            tracing::debug!(
                hits = cache_stats.hits,
                misses = cache_stats.misses,
                stale = cache_stats.stale_misses,
                new = cache_stats.misses - cache_stats.stale_misses,
                entries = cache_stats.entries,
                "text cache"
            );
        }

        // Phase 0a: Render band-0 main tree quads into the scene texture.
        // Bands above 0 (content lifted above some text z) render after the
        // scroll blits and their preceding text bands, further below.
        //
        // Phase ordering note: the main tree renders BEFORE scroll RTTs so
        // that scroll-internal backdrop quads can sample scene_tex (which now
        // contains main tree content). The scroll RTT blits then composite
        // the scroll content over the main tree at their final screen
        // positions — between band 0 and the first text band, so scroll
        // containers keep their pre-band position under lifted main content.
        self.render_clipped_quad_groups(
            encoder,
            &scene_view,
            &group_ranges,
            load_op,
            frame_uniforms_offset,
            width,
            height,
            scale,
            time,
            textures,
            needs_stencil,
            |gr| {
                gr.overlay_index.is_none()
                    && gr.screen_layer.is_none()
                    && !gr.shared_element
                    && gr.scroll_container_key.is_none()
                    && gr.z_band == 0
            },
        )?;

        // Phase 0b: Render each fresh scroll container into its own RTT.
        // Backdrop quads inside a scroll subtree sample scene_tex via
        // run_backdrop_sub_pass — that's why this happens after Phase 0a.
        for (key, target, origin) in &scroll_rtt_targets {
            let key_ref = key.clone();

            // Every pass into this RTT views content space through
            // (viewport_offset = texture origin, viewport_size = texture
            // size): instance data stays in window space, the vertex shader
            // translates, and the fragment clip test maps back.
            let rtt_frame_uniforms_offset = {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let mut rtt_uniforms = SdfFrameUniforms::without_cursor(
                    [target.width as f32, target.height as f32],
                    time,
                )
                .with_blend_space(self.blend_space())
                .with_debug_mode(self.state.debug_mode)
                .with_scale(self.state.scale_factor);
                rtt_uniforms.viewport_offset = *origin;
                resources
                    .sdf_pipeline
                    .write_frame_uniforms(queue, &rtt_uniforms)
            };

            // The container's z-bands interleave its quads and text exactly
            // like the main phase: quad band k → text band k → quad band
            // k + 1. One band (the classic quads-then-text pair) when nothing
            // in the container is lifted above its text.
            let container_text_bands = text_plan
                .scroll
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, bands)| bands.as_slice())
                .unwrap_or(&[]);
            let num_container_bands = container_text_bands
                .len()
                .max(phase_cuts.scroll.get(key).map(|c| c.len() + 1).unwrap_or(1));

            // Tracks whether any pass has cleared the RTT yet: the first
            // content band clears, later bands load, and a band with no quads
            // (text-only container, or text-first band) clears explicitly so
            // text never lands on an uninitialized or stale texture.
            let mut rtt_cleared = false;
            for band in 0..num_container_bands {
                let band_marker = band as u32;
                let has_band_quads = group_ranges.iter().any(|gr| {
                    gr.scroll_container_key.as_deref() == Some(key_ref.as_str())
                        && gr.z_band == band_marker
                });

                if has_band_quads {
                    self.render_groups_to_layer_target(
                        encoder,
                        target,
                        |gr| {
                            gr.scroll_container_key.as_deref() == Some(key_ref.as_str())
                                && gr.z_band == band_marker
                        },
                        !rtt_cleared,
                        &group_ranges,
                        rtt_frame_uniforms_offset,
                        *origin,
                        needs_stencil,
                        textures,
                        time,
                        scale,
                    )?;
                    rtt_cleared = true;
                } else if !rtt_cleared {
                    let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Content Layer RTT Clear"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target.view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    rtt_cleared = true;
                }

                // This band's text, into the same RTT.
                #[cfg(feature = "text")]
                if let Some((pg, sg, sdfg, vg)) = container_text_bands.get(band) {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    render_text_groups_to_target(
                        resources,
                        &device,
                        queue,
                        encoder,
                        &target.view,
                        pg,
                        sg,
                        sdfg,
                        self.state.text_buffer_capacity,
                        target.width,
                        target.height,
                        *origin,
                    )?;
                    // Vibrant text adapts to what's behind it — here, the
                    // container's own content. Copy the RTT to the scene
                    // texture (a texture can't be sampled while it's the
                    // render target) and run the vibrant pass into the RTT
                    // with this container's origin.
                    for &(start, count, ref config) in vg {
                        if count == 0 {
                            continue;
                        }
                        self.blit_output_to_scene(
                            &device,
                            queue,
                            encoder,
                            &target.view,
                            target.width,
                            target.height,
                        )?;
                        self.render_vibrant_text_instance_range(
                            &device,
                            encoder,
                            &target.view,
                            start,
                            count,
                            config,
                            false,
                            target.width,
                            target.height,
                            *origin,
                        )?;
                    }
                }
            }

            let entry = self.content_layer_cache.get_or_create(key);
            entry.target = Some(std::sync::Arc::clone(target));
            // Record the offset this content was actually positioned with and
            // the coverage margins rendered around it — validity later
            // compares them against the offset a frame wants to show.
            let (rendered_offset, coverage) = scroll_containers
                .iter()
                .find(|sc| sc.key == *key)
                .map(|sc| (sc.offset, sc.overscan))
                .unwrap_or(((0.0, 0.0), [0.0; 4]));
            entry.mark_rendered(rendered_offset, coverage, rebuild_counter, quiescent);
        }

        // Clear blit pipeline bind group cache after replacing RTT targets.
        // The cache keys are raw memory addresses of wgpu::TextureView values.
        // When a new Arc<ViewTreeTarget> is allocated at the same heap address
        // as a previously freed target, the cache returns a stale bind group
        // pointing to the old GPU texture, causing the blit to show old content.
        if !scroll_rtt_targets.is_empty()
            && let Some(resources) = self.resources.as_ref()
        {
            resources.blit_pipeline.clear_bind_group_cache();
        }

        // Phase 0c: Blit each scroll container's texture into the scene in
        // the z-band its view falls in — band 0 here, the rest inside the
        // upper-band loop below — so main content lifted above a container
        // paints over its blit and content at or below its z stays beneath.
        let container_band = |key: &str| -> u32 {
            scroll_containers
                .iter()
                .find(|sc| sc.key == key)
                .map(|sc| super::z_band::band_of(&phase_cuts.main, sc.z))
                .unwrap_or(0)
        };
        self.blit_scroll_containers(
            encoder,
            &device,
            &scene_view,
            scroll_keys.iter().filter(|key| container_band(key) == 0),
            scroll_containers,
            scale,
            width,
            height,
        )?;
        self.draw_clipped_text_phase(
            &device,
            encoder,
            &scene_view,
            &text_plan.plain[0][0],
            &text_plan.styled[0][0],
            &text_plan.sdf[0][0],
            &text_plan.vibrant[0][0],
            width,
            height,
        )?;

        // Main z-bands above 0: each holds content lifted above the text
        // band(s) beneath it — quads and atomic filter layers that paint over
        // that text (the gel button's top shine washing its label) — followed
        // by the band's own text. Absent with no cuts (the common case).
        for band in 1..num_main_bands {
            let band_marker = band as u32;
            self.render_clipped_quad_groups(
                encoder,
                &scene_view,
                &group_ranges,
                wgpu::LoadOp::Load,
                frame_uniforms_offset,
                width,
                height,
                scale,
                time,
                textures,
                needs_stencil,
                |gr| {
                    gr.overlay_index.is_none()
                        && gr.screen_layer.is_none()
                        && !gr.shared_element
                        && gr.scroll_container_key.is_none()
                        && gr.z_band == band_marker
                },
            )?;
            self.blit_scroll_containers(
                encoder,
                &device,
                &scene_view,
                scroll_keys
                    .iter()
                    .filter(|key| container_band(key) == band_marker),
                scroll_containers,
                scale,
                width,
                height,
            )?;
            self.draw_clipped_text_phase(
                &device,
                encoder,
                &scene_view,
                &text_plan.plain[0][band],
                &text_plan.styled[0][band],
                &text_plan.sdf[0][band],
                &text_plan.vibrant[0][band],
                width,
                height,
            )?;
        }

        // Edit decoration quads (caret, selection) render AFTER text so the caret
        // appears on top of text glyphs. The non-clipped path handles this via
        // z-sorted interleaving, but the clipped path renders quads and text in
        // separate phases — so edit decorations need their own post-text pass.
        if edit_quad_count > 0 {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Lumina Edit Decoration Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &scene_view,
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
                multiview_mask: None,
            });

            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
            render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
            render_pass.set_bind_group(
                2,
                resources.sdf_pipeline.frame_uniforms_bind_group(),
                &[frame_uniforms_offset],
            );
            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, resources.background_buffer.slice());

            crate::compositor::texture_batching::draw_textured_instances(
                &mut render_pass,
                &self.state.scaled_quad_buffer,
                edit_quad_start,
                edit_quad_count,
                &resources.materials,
                textures,
                None,
                resources.sdf_pipeline.dummy_texture_bind_group(),
            );
        }

        // Main-tree fade layers: flattened fading subtrees blit here, after
        // the main content and text (a fading toast covers what's beneath it,
        // text included) and before screen transitions and overlays (which
        // still draw on top).
        self.draw_fade_composites(
            &device,
            encoder,
            &scene_view,
            fade_composites,
            None,
            scale,
            width,
            height,
        )?;

        // Screen-transition phases: each screen renders into a target of its
        // own — quads and text interleaved per z-band exactly like the main
        // phase — and that target composites into the scene, back to front.
        //
        // Rendering a screen alone is what makes it an isolated layer: a
        // backdrop stratum inside it samples the target, which holds only this
        // screen's own content, so a frosted surface blurs the screen it
        // belongs to rather than whatever the screen is sliding over. The
        // composite carries the layer's opacity, so a dimmed screen fades as
        // one image instead of per primitive.
        //
        // These composite after the main phase and before the overlay phases,
        // so the on-top screen occludes the beneath screen's text and both sit
        // beneath any overlay opened during the transition.
        // A screen is rendered once and composited for every frame it slides.
        // Each entry is (composite, origin, size, target, already_rendered):
        // a cache hit brings its texture forward untouched, a miss allocates.
        //
        // Every target is resolved before any of them renders, and they all
        // stay alive until the last composite. Allocating one per iteration
        // would let the first be dropped and the second land on the same heap
        // address — and the blit pipeline caches bind groups by texture-view
        // address, so the second screen would composite the first's pixels.
        // The transition ended: release both viewport-sized textures rather
        // than holding them for the life of the compositor. The scroll cache
        // shipped exactly this leak by only evicting when the cache was
        // non-empty.
        if screen_composites.is_empty()
            && self.screen_snapshots.clear()
            && let Some(resources) = self.resources.as_ref()
        {
            resources.blit_pipeline.clear_bind_group_cache();
        }

        let mut allocated_any = false;
        let screen_targets: Vec<_> = screen_composites
            .iter()
            .filter_map(|composite| {
                let (origin, (tex_w, tex_h)) =
                    screen_rtt_geometry.get(&composite.layer).copied()?;
                let key = crate::compositor::screen_snapshot::SnapshotKey {
                    content: composite.content_key,
                    physical_size: (tex_w, tex_h),
                };
                // The same decision the region budget was computed against —
                // looked up, not re-derived, so the two cannot disagree.
                let (target, rendered) = match screen_snapshot_hits.get(&composite.layer) {
                    Some(target) => (std::sync::Arc::clone(target), true),
                    None => {
                        allocated_any = true;
                        (
                            std::sync::Arc::new(crate::compositor::resources::ViewTreeTarget::new(
                                &device,
                                surface_format,
                                tex_w,
                                tex_h,
                            )),
                            false,
                        )
                    }
                };
                Some((composite, origin, (tex_w, tex_h), target, rendered, key))
            })
            .collect();
        // Only when a target was actually allocated: a freed texture's address
        // can be reused, so anything cached against it would describe the wrong
        // texture. Clearing on every frame instead would throw away the cache
        // this slice exists to build.
        if allocated_any && let Some(resources) = self.resources.as_ref() {
            resources.blit_pipeline.clear_bind_group_cache();
        }

        for (composite, origin, (tex_w, tex_h), target, already_rendered, key) in &screen_targets {
            let (origin, tex_w, tex_h) = (*origin, *tex_w, *tex_h);

            // A screen already in the cache skips straight to its composite —
            // this is the whole point of the slice.
            if *already_rendered {
                self.composite_screen(
                    &device,
                    encoder,
                    target,
                    composite,
                    &scene_view,
                    scale,
                    width,
                    height,
                );
                continue;
            }

            // Every pass into this target views the screen's space through
            // (viewport_offset = the screen's origin, viewport_size = texture
            // size): instance data stays in the screen's own coordinates, the
            // vertex shader translates, and the fragment clip test maps back.
            let screen_uniforms_offset = {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let mut uniforms =
                    SdfFrameUniforms::without_cursor([tex_w as f32, tex_h as f32], time)
                        .with_blend_space(self.blend_space())
                        .with_debug_mode(self.state.debug_mode)
                        .with_scale(self.state.scale_factor);
                uniforms.viewport_offset = origin;
                resources
                    .sdf_pipeline
                    .write_frame_uniforms(queue, &uniforms)
            };

            let layer_marker = composite.layer;
            let phase = 1 + layer_marker as usize;
            let num_bands = text_plan.plain[phase].len();
            // The first band into this target clears it; later bands compose
            // over the earlier ones (and over any text band between them).
            let mut cleared = false;
            for band in 0..num_bands {
                let band_marker = band as u32;
                let has_band_quads = group_ranges
                    .iter()
                    .any(|gr| gr.screen_layer == Some(layer_marker) && gr.z_band == band_marker);

                if has_band_quads {
                    self.render_groups_to_layer_target(
                        encoder,
                        target,
                        |gr| gr.screen_layer == Some(layer_marker) && gr.z_band == band_marker,
                        !cleared,
                        &group_ranges,
                        screen_uniforms_offset,
                        origin,
                        needs_stencil,
                        textures,
                        time,
                        scale,
                    )?;
                    cleared = true;
                } else if !cleared {
                    // A text-first band must not land on an uninitialized
                    // texture.
                    let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Screen Layer Clear"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target.view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    cleared = true;
                }

                // This band's text, into the same target.
                #[cfg(feature = "text")]
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    render_text_groups_to_target(
                        resources,
                        &device,
                        queue,
                        encoder,
                        &target.view,
                        &text_plan.plain[phase][band],
                        &text_plan.styled[phase][band],
                        &text_plan.sdf[phase][band],
                        self.state.text_buffer_capacity,
                        tex_w,
                        tex_h,
                        origin,
                    )?;
                    // Vibrant text adapts to what's behind it — here, the
                    // screen's own content. Copy the target to the scene
                    // scratch texture (a texture can't be sampled while it is
                    // the render target) and run the vibrant pass into it.
                    for &(start, count, ref config) in &text_plan.vibrant[phase][band] {
                        if count == 0 {
                            continue;
                        }
                        self.blit_output_to_scene(
                            &device,
                            queue,
                            encoder,
                            &target.view,
                            tex_w,
                            tex_h,
                        )?;
                        self.render_vibrant_text_instance_range(
                            &device,
                            encoder,
                            &target.view,
                            start,
                            count,
                            config,
                            false,
                            tex_w,
                            tex_h,
                            origin,
                        )?;
                    }
                }
            }

            // A screen that advances with the clock is rendered fresh every
            // frame and never stored — an entry for it could only ever serve a
            // frozen image. Any stale entry for this layer goes with it, so a
            // screen that becomes animated mid-flight cannot fall back on what
            // it looked like before.
            if composite.cacheable {
                self.screen_snapshots
                    .insert(composite.layer, std::sync::Arc::clone(target), *key);
            } else {
                self.screen_snapshots.remove(composite.layer);
            }
            self.composite_screen(
                &device,
                encoder,
                target,
                composite,
                &scene_view,
                scale,
                width,
                height,
            );
        }

        // Shared-element phase: every flying morph's quads, then the morphs'
        // text, interleaved per z-band. Renders after the screen phases (a
        // hero flies above both screens) and before the overlay phases (a
        // modal opened mid-morph still wins).
        if has_shared_phase {
            let phase = 1 + num_screen_layers;
            let num_bands = text_plan.plain[phase].len();
            for band in 0..num_bands {
                let band_marker = band as u32;
                self.render_clipped_quad_groups(
                    encoder,
                    &scene_view,
                    &group_ranges,
                    wgpu::LoadOp::Load,
                    frame_uniforms_offset,
                    width,
                    height,
                    scale,
                    time,
                    textures,
                    needs_stencil,
                    |gr| gr.shared_element && gr.z_band == band_marker,
                )?;
                self.draw_clipped_text_phase(
                    &device,
                    encoder,
                    &scene_view,
                    &text_plan.plain[phase][band],
                    &text_plan.styled[phase][band],
                    &text_plan.sdf[phase][band],
                    &text_plan.vibrant[phase][band],
                    width,
                    height,
                )?;
            }
        }

        // Phases after screen layers: per-overlay quads, then overlay text,
        // interleaved per z-band.
        for overlay_idx in 0..num_overlays {
            let phase = 1 + num_screen_layers + num_shared_phases + overlay_idx;
            let num_bands = text_plan.plain[phase].len();
            for band in 0..num_bands {
                let band_marker = band as u32;
                self.render_clipped_quad_groups(
                    encoder,
                    &scene_view,
                    &group_ranges,
                    wgpu::LoadOp::Load,
                    frame_uniforms_offset,
                    width,
                    height,
                    scale,
                    time,
                    textures,
                    needs_stencil,
                    |gr| gr.overlay_index == Some(overlay_idx) && gr.z_band == band_marker,
                )?;
                self.draw_clipped_text_phase(
                    &device,
                    encoder,
                    &scene_view,
                    &text_plan.plain[phase][band],
                    &text_plan.styled[phase][band],
                    &text_plan.sdf[phase][band],
                    &text_plan.vibrant[phase][band],
                    width,
                    height,
                )?;
            }

            // This overlay's fade layers blit above its content and text but
            // beneath any later (higher) overlay.
            self.draw_fade_composites(
                &device,
                encoder,
                &scene_view,
                fade_composites,
                Some(overlay_idx),
                scale,
                width,
                height,
            )?;
        }

        // =========================================================================
        // Final blit: scene_tex → caller's target
        // =========================================================================
        // The clipped path renders into `scene_view` (an offscreen, sample-able
        // texture) so that subsequent passes — backdrop blur, vibrant text — can
        // read the in-progress framebuffer. The caller's `target` (swapchain or
        // HDR intermediate) only has `RENDER_ATTACHMENT` usage and cannot be
        // sampled. Copy the finished scene into it now.
        //
        // This blit also retroactively fixes a latent bug in the vibrant-text
        // path (`blit_output_to_scene` previously assumed `target` was sampleable;
        // it isn't, in non-HDR mode). Now that vibrant text is rendered against
        // `scene_view` directly, the `blit_output_to_scene` call inside
        // `draw_clipped_text_phase` becomes a scene-to-scene no-op.
        // Finalize the composed scene to the real output. The clipped path holds
        // the finished frame in `scene_view` (the swapchain / HDR intermediate is
        // not sampleable). When a whole-frame output filter is active this applies
        // it as a single colour-matrix pass; otherwise it is the same verbatim
        // opaque copy as before — partially-transparent edges from the masked-blit
        // and material-composite paths are preserved by the non-blending copy
        // (an alpha-blended copy would re-blend them against the stale destination
        // and darken antialiased edges).
        self.finalize_scene_to_target(
            encoder,
            &device,
            &queue_arc,
            &scene_view,
            target,
            width,
            height,
        )?;

        // =========================================================================
        // Alpha mask + content layer pool cleanup
        // =========================================================================
        if needs_alpha_mask
            && let Some(resources) = self.resources.as_mut()
            && let Some(pool) = resources.alpha_mask_pool.as_mut()
        {
            pool.reset();
        }

        // Return this frame's filter-layer targets (subtree RTT + blur ping-pongs)
        // to the pool for reuse next frame, mirroring the alpha-mask cleanup above.
        if needs_filter
            && let Some(resources) = self.resources.as_mut()
            && let Some(pool) = resources.layer_filter_pool.as_mut()
        {
            pool.reset();
        }

        // The same for this frame's isolation targets (each sum's scratch and
        // accumulation). Not gated on a `needs_` flag: an isolated layer is
        // discovered inside the draw loop, and a pool that is never returned
        // fills up over a handful of frames and then starts refusing targets
        // mid-flight — the morph silently loses a fragment.
        if let Some(resources) = self.resources.as_mut()
            && let Some(pool) = resources.isolation_pool.as_mut()
        {
            pool.reset();
        }

        // Retire filter-layer cache entries unused for a few frames into the cache's
        // reuse pool (so an animating filter recycles textures rather than churning).
        self.layer_filter_cache.end_frame(self.frame_number, 4);

        // Content layer cleanup: evict stale cache entries (their Arc<ViewTreeTarget>
        // drops automatically, freeing GPU textures for removed scroll containers).
        // Gated on cache contents, not this frame's scroll keys — removing the
        // *last* cached container is exactly the frame with no scroll keys, and
        // its full-window textures must still fall out of the window.
        if !self.content_layer_cache.is_empty() {
            let dropped = self.content_layer_cache.evict_stale(rebuild_counter, 60);
            // The blit pipeline's bind-group cache is keyed on texture-view
            // addresses; a dropped entry's Arc frees its texture, and a later
            // allocation can land at the same address and be served a stale
            // bind group. Clear it whenever eviction actually dropped entries.
            if dropped > 0
                && let Some(resources) = self.resources.as_ref()
            {
                resources.blit_pipeline.clear_bind_group_cache();
            }
        }

        Ok(())
    }

    /// Builds the frame's [`ClippedTextPlan`]: partitions the queued text
    /// between the render phases (main, screen-transition layers, overlays,
    /// scroll containers, filter layers) and the z-bands within each, then
    /// accumulates every phase's glyph instances into the shared text
    /// buffers and uploads each buffer once — multiple `queue.write_buffer`
    /// calls to the same offset before submit would clobber each other, so
    /// every phase draws sub-ranges of this single upload.
    ///
    /// Filtered text is routed into its layer's entry in `group_ranges`
    /// (extending the layer's cache key so a text edit re-blurs) rather than
    /// into the plan's phases.
    #[cfg(feature = "text")]
    fn accumulate_clipped_text(
        &mut self,
        queue: &wgpu::Queue,
        scale: f32,
        num_screen_layers: usize,
        has_shared_phase: bool,
        num_overlays: usize,
        phase_cuts: &PhaseCuts,
        group_ranges: &mut [ClippedGroupRange],
    ) -> Result<ClippedTextPlan, CompositorError> {
        // Overlay and screen-transition counts were computed from group
        // metadata before quad conversion (the z-band cut computation needs
        // them), with the same emptiness rule the range-building loop uses —
        // so they match group_ranges exactly. Screen transitions composite
        // two whole screens in a band between the main content and the
        // overlays, each screen in its own phase so the on-top screen
        // occludes the beneath screen's text.
        // Take all queued text for partitioning between phases
        let all_text = std::mem::take(&mut self.state.queued_text);

        // Carve out filtered text first: glyphs inside a `filter` subtree are drawn
        // into that layer's RTT by the filter dispatch arm (so they blur *with* the
        // layer's quads), never in the normal phases below. Vibrant text samples the
        // live backdrop and is not blurred yet, so it stays in the normal flow and
        // renders unfiltered (as before) rather than vanishing.
        let (filtered_text, all_text): (Vec<_>, Vec<_>) = all_text
            .into_iter()
            .partition(|t| t.filter_layer.is_some() && t.vibrant.is_none());
        if all_text.iter().any(|t| t.filter_layer.is_some()) {
            tracing::debug!(
                "vibrant text inside a layer filter is not blurred yet (it samples \
                 the live backdrop); rendering it unfiltered"
            );
        }

        // Isolated-layer text carves out the same way and for the same reason:
        // a morph fragment's glyphs must flatten *with* their layer's quads so
        // the pair's weighted sum sees one finished image per endpoint. Left in
        // normal flow they would composite source-over above the sum and bring
        // the cross-fade sag back with them.
        let (isolated_text, all_text): (Vec<_>, Vec<_>) = all_text
            .into_iter()
            .partition(super::clip_planning::is_isolation_carved_text);
        if all_text.iter().any(|t| t.isolated_layer.is_some()) {
            tracing::debug!(
                "vibrant text inside an isolated layer cannot flatten with it (it \
                 samples the live backdrop); compositing it above the sum"
            );
        }

        // Main-phase text first — the shared predicate keeps this partition
        // and the z-band cut computation in exact agreement about which text
        // the main phase owns. Everything else cascades into the special
        // phases below.
        let (main_text, special_text): (Vec<_>, Vec<_>) = all_text
            .into_iter()
            .partition(|t| is_main_phase_text(t, has_shared_phase));

        let (below_overlay, overlay_text): (Vec<_>, Vec<_>) = special_text
            .into_iter()
            .partition(|t| t.z_index < OVERLAY_Z_OFFSET);

        // Below-overlay specials are screen-transition text, shared-element
        // text, or scroll-container text. The screen tag and the shared band
        // are carved first: a scroll-keyed item belonging to a screen or a
        // morph left the scroll flow with it, matching the group routing.
        let (screen_text, below_screen): (Vec<_>, Vec<_>) = if num_screen_layers > 0 {
            below_overlay
                .into_iter()
                .partition(crate::compositor::clip_planning::is_screen_transition_text)
        } else {
            (Vec::new(), below_overlay)
        };
        let (shared_text, scroll_text): (Vec<_>, Vec<_>) = if has_shared_phase {
            below_screen.into_iter().partition(|t| {
                crate::compositor::clip_planning::in_shared_element_band(t.z_index, true)
            })
        } else {
            (Vec::new(), below_screen)
        };

        // Partitions one phase's text into its z-bands: band k renders
        // between that phase's quad bands k and k+1. One band (everything in
        // band 0) when the phase has no cuts — the unbanded structure.
        let band_partition = |items: Vec<crate::compositor::state::QueuedText>,
                              cuts: &[f32]|
         -> Vec<Vec<crate::compositor::state::QueuedText>> {
            let mut bands: Vec<Vec<_>> = (0..=cuts.len()).map(|_| Vec::new()).collect();
            for t in items {
                // band_of returns at most cuts.len(), the last band's index.
                let band = super::z_band::band_of(cuts, t.z_index) as usize;
                if let Some(bucket) = bands.get_mut(band) {
                    bucket.push(t);
                }
            }
            bands
        };
        let main_text_bands = band_partition(main_text, &phase_cuts.main);

        // =====================================================================
        // PREPARE: Accumulate ALL text instances across all phases into one
        // buffer, tracking per-phase clip groups for later draw calls.
        // This mirrors the non-clipped path's accumulate_text_instances pattern.
        // =====================================================================

        // Phases, in render order: main, screen layers, shared elements,
        // overlays — each indexed [phase][z_band] (band count varies per
        // phase).
        let num_phases = 1 + num_screen_layers + usize::from(has_shared_phase) + num_overlays;
        let mut phase_plain_groups: Vec<Vec<ClipGroups>> = Vec::with_capacity(num_phases);
        let mut phase_styled_groups: Vec<Vec<ClipGroups>> = Vec::with_capacity(num_phases);
        let mut phase_sdf_groups: Vec<Vec<ClipGroups>> = Vec::with_capacity(num_phases);
        let mut phase_vibrant_groups: Vec<Vec<VibrantGroups>> = Vec::with_capacity(num_phases);

        self.state.scaled_text_buffer.clear();
        self.state.scaled_styled_text_buffer.clear();
        self.state.scaled_vibrant_text_buffer.clear();
        #[cfg(feature = "text-sdf")]
        self.state.scaled_sdf_text_buffer.clear();

        // Advance text instance cache frame — resets per-frame stats and evicts stale entries.
        // Without this, hit/miss counters accumulate forever and stale entries are never cleaned up.
        self.state.text_instance_cache.advance_frame();

        // Helper: accumulate text items for one phase, returning clip groups
        // for plain and styled text.
        let accumulate_phase =
            |items: &[crate::compositor::state::QueuedText],
             state: &mut crate::compositor::state::CompositorState,
             resources: &mut crate::compositor::resources::CompositorResources,
             queue: &wgpu::Queue,
             scale: f32|
             -> Result<(ClipGroups, ClipGroups, ClipGroups, VibrantGroups), CompositorError> {
                let mut plain_groups: ClipGroups = Vec::new();
                let mut styled_groups: ClipGroups = Vec::new();
                #[cfg_attr(not(feature = "text-sdf"), allow(unused_mut))]
                let mut sdf_groups: ClipGroups = Vec::new();
                let mut vibrant_groups: VibrantGroups = Vec::new();
                #[cfg(feature = "text-sdf")]
                let sdf_ready = resources.has_sdf_text_support();
                #[cfg(feature = "text-sdf")]
                let sdf_start: u32 = state.scaled_sdf_text_buffer.len() as u32;
                let mut current_plain_clip: Option<Option<[f32; 4]>> = None;
                let mut current_styled_clip: Option<Option<[f32; 4]>> = None;
                let mut plain_group_start: u32 = state.scaled_text_buffer.len() as u32;
                let mut styled_group_start: u32 = state.scaled_styled_text_buffer.len() as u32;

                for text in items {
                    if let Some(config) = text.vibrant {
                        let vibrant_before = state.scaled_vibrant_text_buffer.len() as u32;
                        crate::compositor::render::text_helpers::accumulate_vibrant_text_instances(
                            state, resources, queue, text, scale,
                        )?;
                        let vibrant_after = state.scaled_vibrant_text_buffer.len() as u32;
                        if vibrant_after > vibrant_before {
                            // Set per-instance clip_rect for fragment-shader clipping
                            let phys_clip = match text.clip_bounds {
                                Some([x, y, w, h]) => [x * scale, y * scale, w * scale, h * scale],
                                None => [0.0, 0.0, 100_000.0, 100_000.0],
                            };
                            for i in (vibrant_before as usize)..(vibrant_after as usize) {
                                state.scaled_vibrant_text_buffer[i].clip_rect = phys_clip;
                            }
                            vibrant_groups.push((
                                vibrant_before,
                                vibrant_after - vibrant_before,
                                config,
                            ));
                        }
                        continue;
                    }

                    // Scalable lane: SDF instances carry their clip in
                    // clip_rect, so one contiguous range per phase band
                    // suffices (finalized after the loop). Falls through to
                    // the raster lanes when SDF resources are unavailable —
                    // and for styled (shadow/outline) text, whose raster
                    // stroke is exact where the true-SDF stroke is not.
                    #[cfg(feature = "text-sdf")]
                    if sdf_ready && text.scalable && text.style.is_none() {
                        crate::compositor::render::text_helpers::accumulate_sdf_text_instances(
                            state, resources, queue, text, scale,
                        )?;
                        continue;
                    }

                    let plain_before = state.scaled_text_buffer.len() as u32;
                    let styled_before = state.scaled_styled_text_buffer.len() as u32;

                    crate::compositor::render::text_helpers::accumulate_text_instances(
                        state, resources, queue, text, scale,
                    )?;

                    let plain_after = state.scaled_text_buffer.len() as u32;
                    let styled_after = state.scaled_styled_text_buffer.len() as u32;

                    // Set per-instance clip_rect for fragment-shader clipping
                    let phys_clip = match text.clip_bounds {
                        Some([x, y, w, h]) => [x * scale, y * scale, w * scale, h * scale],
                        None => [0.0, 0.0, 100_000.0, 100_000.0],
                    };
                    for i in (plain_before as usize)..(plain_after as usize) {
                        state.scaled_text_buffer[i].clip_rect = phys_clip;
                    }
                    for i in (styled_before as usize)..(styled_after as usize) {
                        state.scaled_styled_text_buffer[i].clip_rect = phys_clip;
                    }

                    // Track plain text clip groups
                    if plain_after > plain_before && current_plain_clip != Some(text.clip_bounds) {
                        if let Some(prev) = current_plain_clip {
                            let count = plain_before - plain_group_start;
                            if count > 0 {
                                plain_groups.push((prev, plain_group_start, count));
                            }
                        }
                        current_plain_clip = Some(text.clip_bounds);
                        plain_group_start = plain_before;
                    }

                    // Track styled text clip groups
                    if styled_after > styled_before && current_styled_clip != Some(text.clip_bounds)
                    {
                        if let Some(prev) = current_styled_clip {
                            let count = styled_before - styled_group_start;
                            if count > 0 {
                                styled_groups.push((prev, styled_group_start, count));
                            }
                        }
                        current_styled_clip = Some(text.clip_bounds);
                        styled_group_start = styled_before;
                    }
                }

                // Finalize last groups
                if let Some(bounds) = current_plain_clip {
                    let count = state.scaled_text_buffer.len() as u32 - plain_group_start;
                    if count > 0 {
                        plain_groups.push((bounds, plain_group_start, count));
                    }
                }
                if let Some(bounds) = current_styled_clip {
                    let count = state.scaled_styled_text_buffer.len() as u32 - styled_group_start;
                    if count > 0 {
                        styled_groups.push((bounds, styled_group_start, count));
                    }
                }

                #[cfg(feature = "text-sdf")]
                {
                    let sdf_end = state.scaled_sdf_text_buffer.len() as u32;
                    if sdf_end > sdf_start {
                        sdf_groups.push((None, sdf_start, sdf_end - sdf_start));
                    }
                }

                Ok((plain_groups, styled_groups, sdf_groups, vibrant_groups))
            };

        // Phase 0: main (non-scroll) text, one entry per z-band.
        {
            let mut pg_bands = Vec::with_capacity(main_text_bands.len());
            let mut sg_bands = Vec::with_capacity(main_text_bands.len());
            let mut sdfg_bands = Vec::with_capacity(main_text_bands.len());
            let mut vg_bands = Vec::with_capacity(main_text_bands.len());
            for band_text in &main_text_bands {
                let (pg, sg, sdfg, vg) = accumulate_phase(
                    band_text,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?;
                pg_bands.push(pg);
                sg_bands.push(sg);
                sdfg_bands.push(sdfg);
                vg_bands.push(vg);
            }
            phase_plain_groups.push(pg_bands);
            phase_styled_groups.push(sg_bands);
            phase_sdf_groups.push(sdfg_bands);
            phase_vibrant_groups.push(vg_bands);
        }

        // Accumulate scroll container text (per-key, per-band groups for RTT
        // rendering — each container is banded by its own cuts).
        let mut scroll_text_phases: Vec<(
            String,
            Vec<(ClipGroups, ClipGroups, ClipGroups, VibrantGroups)>,
        )> = Vec::new();
        {
            // Group scroll text by container key
            let mut by_key: std::collections::HashMap<String, Vec<_>> =
                std::collections::HashMap::new();
            for t in scroll_text {
                if let Some(ref key) = t.scroll_container_key {
                    by_key.entry(key.clone()).or_default().push(t);
                }
            }
            for (key, items) in by_key {
                let cuts = phase_cuts
                    .scroll
                    .get(&key)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut bands = Vec::with_capacity(cuts.len() + 1);
                for band_text in band_partition(items, cuts) {
                    bands.push(accumulate_phase(
                        &band_text,
                        &mut self.state,
                        self.resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?,
                        queue,
                        scale,
                    )?);
                }
                scroll_text_phases.push((key, bands));
            }
        }

        // Filtered text: route each filtered subtree's glyphs into its layer's RTT.
        // Like the scroll phase above, each layer's text is accumulated into the
        // shared instance buffers and tracked as its own ranges — but in that
        // layer's RTT-local space (positions shifted by the padded RTT origin), and
        // handed to the matching group so the filter dispatch arm draws it between
        // the layer's quad pass and its blur.
        {
            let mut by_layer: std::collections::HashMap<u64, Vec<_>> =
                std::collections::HashMap::new();
            for t in filtered_text {
                if let Some(id) = t.filter_layer {
                    by_layer.entry(id).or_default().push(t);
                }
            }
            for (id, items) in by_layer {
                // Match this glyph run to its group by filter identity. If the
                // filtered element produced no quad group this frame, drop the text
                // rather than mis-route it — it has no layer to blur into.
                let Some(gi) = group_ranges
                    .iter()
                    .position(|gr| gr.filter.as_ref().map(|f| f.identity()) == Some(id))
                else {
                    continue;
                };
                // Padded RTT origin in LOGICAL px (the element box minus the chain's
                // left/top halo). Shifting glyph positions by -origin lands them in
                // RTT-local space; accumulation then scales by `scale` to physical,
                // matching the viewport the arm renders the RTT at.
                // Only filtered groups reach this arm; a missing filter is
                // a grouping bug upstream — skip rather than panic.
                let Some(f) = group_ranges[gi].filter.as_ref() else {
                    continue;
                };
                let (origin_x, origin_y) = {
                    let [pad_l, pad_t, _, _] = f.chain.spatial_padding();
                    (f.bounds[0] - pad_l, f.bounds[1] - pad_t)
                };
                let shifted: Vec<_> = items
                    .into_iter()
                    .map(|mut t| {
                        t.position[0] -= origin_x;
                        t.position[1] -= origin_y;
                        // Full-bleed: the subtree renders unclipped into the RTT and
                        // the ancestor clip applies at the composite (filter first,
                        // ancestor clip second) — exactly as the layer's quads do.
                        t.clip_bounds = None;
                        t
                    })
                    .collect();
                let (pg, sg, sdfg, _vg) = accumulate_phase(
                    &shifted,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?;
                // Extend the layer's cache key with its text so an edit re-blurs —
                // the quad-only fingerprint can't see the glyphs.
                if let Some(base) = group_ranges[gi].filter_cache_key {
                    use std::hash::{Hash, Hasher};
                    let mut h = crate::hash::FastHasher::default();
                    base.hash(&mut h);
                    for t in &shifted {
                        hash_filtered_text(t, &mut h);
                    }
                    group_ranges[gi].filter_cache_key = Some(h.finish());
                }
                group_ranges[gi].filter_text_plain = pg;
                group_ranges[gi].filter_text_styled = sg;
                group_ranges[gi].filter_text_sdf = sdfg;
            }
        }

        // Isolated-layer text: the filtered-text phase's shape, one layer at a
        // time — accumulate each layer's glyphs in *its* local space so the
        // isolation arm can draw them into the layer's target between the
        // quad pass and the weighted add. No cache key to extend: an isolated
        // layer is rebuilt every frame (its weight moves every frame), so
        // there is nothing to reuse across frames.
        {
            // Keyed order, not hash order: the layers' glyphs land in the shared
            // atlas in iteration order, so a `HashMap` here makes the atlas
            // layout — and with it every glyph's texel sampling — vary run to
            // run. Ids are handed out in paint order, so this is paint order.
            let mut by_layer: std::collections::BTreeMap<u64, Vec<_>> =
                std::collections::BTreeMap::new();
            for t in isolated_text {
                if let Some(id) = t.isolated_layer {
                    by_layer.entry(id).or_default().push(t);
                }
            }
            for (id, items) in by_layer {
                let Some(gi) = group_ranges
                    .iter()
                    .position(|gr| gr.isolated_layer.as_ref().map(|l| l.id) == Some(id))
                else {
                    continue;
                };
                // Only isolated groups reach this arm; a missing layer is a
                // grouping bug upstream — skip rather than panic.
                let Some(layer) = group_ranges[gi].isolated_layer.as_ref() else {
                    continue;
                };
                let (origin_x, origin_y) = (layer.bounds[0], layer.bounds[1]);
                let shifted: Vec<_> = items
                    .into_iter()
                    .map(|mut t| {
                        t.position[0] -= origin_x;
                        t.position[1] -= origin_y;
                        // Full-bleed: the layer's rounded clip applies at the
                        // composite, exactly as its quads' does.
                        t.clip_bounds = None;
                        t
                    })
                    .collect();
                let (pg, sg, sdfg, _vg) = accumulate_phase(
                    &shifted,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?;
                group_ranges[gi].layer_text_plain = pg;
                group_ranges[gi].layer_text_styled = sg;
                group_ranges[gi].layer_text_sdf = sdfg;
            }
        }

        // Screen-transition phases: per-layer text, partitioned by the z
        // range each screen was placed in, then banded by the layer's cuts.
        // Pushed before the overlay phases so the phase vectors read
        // [main, screen.., overlay..].
        let mut remaining_screen_text = screen_text;
        for layer in 0..num_screen_layers {
            let layer_marker = layer as u8;
            let (this_text, rest): (Vec<_>, Vec<_>) = remaining_screen_text
                .into_iter()
                .partition(|t| t.screen_layer == Some(layer_marker));
            remaining_screen_text = rest;

            let cuts = phase_cuts
                .screen
                .get(layer)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut pg_bands = Vec::with_capacity(cuts.len() + 1);
            let mut sg_bands = Vec::with_capacity(cuts.len() + 1);
            let mut sdfg_bands = Vec::with_capacity(cuts.len() + 1);
            let mut vg_bands = Vec::with_capacity(cuts.len() + 1);
            for band_text in band_partition(this_text, cuts) {
                let (pg, sg, sdfg, vg) = accumulate_phase(
                    &band_text,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?;
                pg_bands.push(pg);
                sg_bands.push(sg);
                sdfg_bands.push(sdfg);
                vg_bands.push(vg);
            }
            phase_plain_groups.push(pg_bands);
            phase_styled_groups.push(sg_bands);
            phase_sdf_groups.push(sdfg_bands);
            phase_vibrant_groups.push(vg_bands);
        }

        // Shared-element phase text, banded by the shared cuts. Pushed after
        // the screen phases and before the overlays, matching the draw order.
        if has_shared_phase {
            let cuts = phase_cuts.shared.as_slice();
            let mut pg_bands = Vec::with_capacity(cuts.len() + 1);
            let mut sg_bands = Vec::with_capacity(cuts.len() + 1);
            let mut sdfg_bands = Vec::with_capacity(cuts.len() + 1);
            let mut vg_bands = Vec::with_capacity(cuts.len() + 1);
            for band_text in band_partition(shared_text, cuts) {
                let (pg, sg, sdfg, vg) = accumulate_phase(
                    &band_text,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?;
                pg_bands.push(pg);
                sg_bands.push(sg);
                sdfg_bands.push(sdfg);
                vg_bands.push(vg);
            }
            phase_plain_groups.push(pg_bands);
            phase_styled_groups.push(sg_bands);
            phase_sdf_groups.push(sdfg_bands);
            phase_vibrant_groups.push(vg_bands);
        }

        // Phases after screen layers: per-overlay text, banded per overlay.
        let mut remaining_overlay_text = overlay_text;
        for overlay_idx in 0..num_overlays {
            let z_lo = OVERLAY_Z_OFFSET * (overlay_idx + 1) as f32;
            let z_hi = OVERLAY_Z_OFFSET * (overlay_idx + 2) as f32;
            let (this_text, rest): (Vec<_>, Vec<_>) = remaining_overlay_text
                .into_iter()
                .partition(|t| t.z_index >= z_lo && t.z_index < z_hi);
            remaining_overlay_text = rest;

            let cuts = phase_cuts
                .overlay
                .get(overlay_idx)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut pg_bands = Vec::with_capacity(cuts.len() + 1);
            let mut sg_bands = Vec::with_capacity(cuts.len() + 1);
            let mut sdfg_bands = Vec::with_capacity(cuts.len() + 1);
            let mut vg_bands = Vec::with_capacity(cuts.len() + 1);
            for band_text in band_partition(this_text, cuts) {
                let (pg, sg, sdfg, vg) = accumulate_phase(
                    &band_text,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?;
                pg_bands.push(pg);
                sg_bands.push(sg);
                sdfg_bands.push(sdfg);
                vg_bands.push(vg);
            }
            phase_plain_groups.push(pg_bands);
            phase_styled_groups.push(sg_bands);
            phase_sdf_groups.push(sdfg_bands);
            phase_vibrant_groups.push(vg_bands);
        }

        // The draw loops below index these as [main, screen layers, shared
        // elements, overlays] (each phase holding its z-bands) — accumulation
        // order must have produced exactly that.
        debug_assert_eq!(phase_plain_groups.len(), num_phases);
        debug_assert_eq!(phase_styled_groups.len(), num_phases);
        debug_assert_eq!(phase_sdf_groups.len(), num_phases);
        debug_assert_eq!(phase_vibrant_groups.len(), num_phases);

        // =====================================================================
        // Z-NORMALIZE all accumulated instances once
        // =====================================================================
        let global_max_z = self.state.current_max_z.unwrap_or_else(|| {
            let plain_max = self
                .state
                .scaled_text_buffer
                .iter()
                .map(|i| i.z_index[0])
                .fold(1.0_f32, f32::max);
            let styled_max = self
                .state
                .scaled_styled_text_buffer
                .iter()
                .map(|i| i.z_index[0])
                .fold(1.0_f32, f32::max);
            #[cfg(feature = "text-sdf")]
            let sdf_max = self
                .state
                .scaled_sdf_text_buffer
                .iter()
                .map(|i| i.z_index[0])
                .fold(1.0_f32, f32::max);
            #[cfg(not(feature = "text-sdf"))]
            let sdf_max = 1.0_f32;
            plain_max.max(styled_max).max(sdf_max)
        });

        if global_max_z > 0.0 {
            let z_scale = 0.999 / global_max_z;
            for inst in &mut self.state.scaled_text_buffer {
                inst.z_index[0] *= z_scale;
            }
            for inst in &mut self.state.scaled_styled_text_buffer {
                inst.z_index[0] *= z_scale;
            }
            for inst in &mut self.state.scaled_vibrant_text_buffer {
                inst.z_index[0] *= z_scale;
            }
            #[cfg(feature = "text-sdf")]
            for inst in &mut self.state.scaled_sdf_text_buffer {
                inst.z_index[0] *= z_scale;
            }
        }

        // =====================================================================
        // UPLOAD: Single write per buffer type
        // =====================================================================
        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;

            if !self.state.scaled_text_buffer.is_empty()
                && let Some(buf) = resources.text_instance_buffer.as_ref()
            {
                let count = self
                    .state
                    .clamp_text_instances(self.state.scaled_text_buffer.len(), "plain");
                queue.write_buffer(
                    buf,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_text_buffer[..count]),
                );
            }
            if !self.state.scaled_styled_text_buffer.is_empty()
                && let Some(buf) = resources.styled_text_instance_buffer.as_ref()
            {
                let count = self
                    .state
                    .clamp_text_instances(self.state.scaled_styled_text_buffer.len(), "styled");
                queue.write_buffer(
                    buf,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_styled_text_buffer[..count]),
                );
            }
            if !self.state.scaled_vibrant_text_buffer.is_empty()
                && let Some(buf) = resources.vibrant_text_instance_buffer.as_ref()
            {
                let count = self
                    .state
                    .clamp_text_instances(self.state.scaled_vibrant_text_buffer.len(), "vibrant");
                queue.write_buffer(
                    buf,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_vibrant_text_buffer[..count]),
                );
            }
            #[cfg(feature = "text-sdf")]
            if !self.state.scaled_sdf_text_buffer.is_empty()
                && let Some(buf) = resources.sdf_text_instance_buffer.as_ref()
            {
                let count = self
                    .state
                    .clamp_text_instances(self.state.scaled_sdf_text_buffer.len(), "sdf");
                queue.write_buffer(
                    buf,
                    0,
                    bytemuck::cast_slice(&self.state.scaled_sdf_text_buffer[..count]),
                );
            }
        }

        Ok(ClippedTextPlan {
            plain: phase_plain_groups,
            styled: phase_styled_groups,
            sdf: phase_sdf_groups,
            vibrant: phase_vibrant_groups,
            scroll: scroll_text_phases,
        })
    }

    /// Renders a filtered subset of clipped quad groups (non-stencil, stencil, and alpha-mask).
    ///
    /// This is the inner rendering loop extracted from `render_clipped_quads` to support
    /// phased rendering. The `filter` predicate selects which groups to render in this call.
    #[allow(clippy::too_many_arguments)]
    fn render_clipped_quad_groups(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        group_ranges: &[ClippedGroupRange],
        load_op: wgpu::LoadOp<wgpu::Color>,
        frame_uniforms_offset: u32,
        width: u32,
        height: u32,
        scale: f32,
        time: f32,
        textures: Option<&crate::backend::textures::TextureManager>,
        needs_stencil: bool,
        filter: impl Fn(&ClippedGroupRange) -> bool,
    ) -> Result<(), CompositorError> {
        use crate::backend::pipelines::SdfFrameUniforms;

        // --- Alpha-mask pre-processing (data prep only, no render passes) ---
        // Coalesces consecutive alpha-mask groups sharing the same mask into a
        // single RTT + mask + blit cycle. Groups with different masks or separated
        // by non-alpha-mask groups render independently.
        // A filtered group is owned by the filter arm even when it also carries an
        // inherited alpha mask (the mask becomes the composite clip), so it must not
        // be coalesced into the alpha-mask arm.
        let has_alpha_mask_groups = group_ranges
            .iter()
            .any(|g| filter(g) && g.has_alpha_mask && g.filter.is_none());

        /// A coalesced set of alpha-mask groups sharing the same mask shape.
        /// All content renders into one RTT with per-group scissor rects.
        struct CoalescedMask {
            /// Indices into `group_ranges` for all groups in this set.
            group_indices: Vec<usize>,
            mask_x: u32,
            mask_y: u32,
            mask_w: u32,
            mask_h: u32,
            target_idx: usize,
            mask_instance_start: u32,
            mask_instance_count: u32,
        }
        let mut coalesced_masks: Vec<CoalescedMask> = Vec::new();
        // Maps group_idx → index into coalesced_masks (for render loop lookup).
        let mut group_to_coalesced: std::collections::HashMap<usize, usize> =
            std::collections::HashMap::new();

        if has_alpha_mask_groups {
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .clone()
                .ok_or(CompositorError::NotInitialized)?;

            // Lazily initialize pipelines
            if let Some(resources) = self.resources.as_mut() {
                if resources.sdf_mask_write.is_none() {
                    resources.sdf_mask_write =
                        Some(resources.sdf_pipeline.create_mask_write_variant(&device));
                }
                if resources.masked_blit.is_none() {
                    resources.masked_blit =
                        Some(resources.blit_pipeline.create_masked_variant(
                            &device,
                            resources.sdf_pipeline.surface_format(),
                        ));
                }
                if resources.alpha_mask_pool.is_none() {
                    resources.alpha_mask_pool =
                        Some(crate::compositor::resources::AlphaMaskTargetPool::new(
                            resources.sdf_pipeline.surface_format(),
                        ));
                }
            }

            // Collect eligible alpha-mask group indices (filtered, non-empty, valid mask).
            let eligible: Vec<usize> = group_ranges
                .iter()
                .enumerate()
                .filter(|(_, gr)| {
                    filter(gr)
                        && gr.has_alpha_mask
                        && gr.filter.is_none()
                        && gr.content_count() > 0
                        && gr.alpha_mask.is_some()
                })
                .filter(|(_, gr)| {
                    gr.alpha_mask.as_ref().is_some_and(|m| {
                        let w = (m.bounds[2] * scale).ceil() as u32;
                        let h = (m.bounds[3] * scale).ceil() as u32;
                        w > 0 && h > 0
                    })
                })
                .map(|(i, _)| i)
                .collect();

            // Build coalesced sets from consecutive eligible groups with matching masks.
            // Two groups can coalesce only if:
            //   1. Their AlphaMaskRegions match (same bounds, radii, shape, feather)
            //   2. No non-alpha-mask group (that passes the filter) exists between them
            let mut all_mask_instances: Vec<crate::backend::buffers::QuadInstance> = Vec::new();
            let mut ei = 0;
            while ei < eligible.len() {
                let set_start = ei;
                let first_gi = eligible[ei];
                let Some(first_mask) = group_ranges[first_gi].alpha_mask.as_ref() else {
                    continue;
                };
                ei += 1;

                // Try to extend the coalesced set with consecutive eligible entries
                while ei < eligible.len() {
                    let prev_gi = eligible[ei - 1];
                    let curr_gi = eligible[ei];
                    let Some(curr_mask) = group_ranges[curr_gi].alpha_mask.as_ref() else {
                        break;
                    };

                    // Masks must match
                    if !alpha_masks_match(first_mask, curr_mask) {
                        break;
                    }

                    // Check no filtered-in non-alpha-mask group sits between prev_gi and curr_gi
                    let has_interleaved = (prev_gi + 1..curr_gi).any(|between| {
                        let bg = &group_ranges[between];
                        filter(bg) && !bg.has_alpha_mask
                    });
                    if has_interleaved {
                        break;
                    }

                    ei += 1;
                }

                let group_indices: Vec<usize> = eligible[set_start..ei].to_vec();

                // All groups in the set share the same mask bounds
                let mask_region = first_mask;
                let mask_x = (mask_region.bounds[0] * scale) as u32;
                let mask_y = (mask_region.bounds[1] * scale) as u32;
                let mask_w = (mask_region.bounds[2] * scale).ceil() as u32;
                let mask_h = (mask_region.bounds[3] * scale).ceil() as u32;

                let target_idx = {
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    let pool = resources.alpha_mask_pool.as_mut().ok_or_else(|| {
                        CompositorError::RenderFailed("alpha mask pool not initialized".into())
                    })?;
                    pool.acquire(&device, mask_w, mask_h).ok_or_else(|| {
                        CompositorError::RenderFailed("alpha mask target pool exhausted".into())
                    })?
                };

                // One mask quad per coalesced set (not per group)
                let mask_quad = crate::api::Quad {
                    position: [0.0, 0.0, 0.5],
                    size: [mask_w as f32, mask_h as f32],
                    style: crate::api::Style::new()
                        .background(crate::api::Color::linear(
                            1.0,
                            1.0,
                            1.0,
                            mask_region.feather * scale,
                        ))
                        .corner_radii([
                            mask_region.corner_radii[0] * scale,
                            mask_region.corner_radii[1] * scale,
                            mask_region.corner_radii[2] * scale,
                            mask_region.corner_radii[3] * scale,
                        ])
                        .shape(mask_region.shape),
                    render_layer: Default::default(),
                    camera: None,
                };
                let instances = self.convert_quads(&[mask_quad]);
                let mask_instance_start = all_mask_instances.len() as u32;
                let mask_instance_count = instances.len() as u32;
                all_mask_instances.extend(instances);

                let coalesced_idx = coalesced_masks.len();
                for &gi in &group_indices {
                    group_to_coalesced.insert(gi, coalesced_idx);
                }

                tracing::debug!(
                    group_count = group_indices.len(),
                    groups = ?group_indices,
                    mask_bounds = ?[mask_x, mask_y, mask_w, mask_h],
                    "Coalesced alpha-mask groups"
                );

                coalesced_masks.push(CoalescedMask {
                    group_indices,
                    mask_x,
                    mask_y,
                    mask_w,
                    mask_h,
                    target_idx,
                    mask_instance_start,
                    mask_instance_count,
                });
            }

            // Sync materials/polygons (style sync deferred until after compact conversion)
            if !coalesced_masks.is_empty()
                && let Some(resources) = self.resources.as_mut()
            {
                let mat_sync = resources
                    .materials
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                let grad_sync = resources
                    .gradients
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                let poly_sync = resources
                    .polygons
                    .sync(&device, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                let any_rebuild = mat_sync.needs_bind_group_rebuild()
                    || grad_sync.needs_bind_group_rebuild()
                    || poly_sync.needs_bind_group_rebuild();
                if any_rebuild {
                    resources.materials_gradients_bind_group = resources
                        .sdf_pipeline
                        .create_materials_gradients_bind_group(
                            &device,
                            resources.materials.gpu_buffer(),
                            resources.gradients.gpu_buffer(),
                            resources.polygons.gpu_buffer(),
                            resources.styles.gpu_buffer(),
                            resources.materials.shadow_gpu_buffer(),
                        );
                }
            }

            // Convert mask QuadInstances to CompactInstances and upload
            if !all_mask_instances.is_empty() {
                let device_ref = self
                    .state
                    .stored_device
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?
                    .clone();
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let compact_masks: Vec<crate::backend::buffers::CompactInstance> =
                    all_mask_instances
                        .iter()
                        .map(|q| {
                            let style = crate::backend::buffers::InstanceStyle::from_quad(q);
                            let style_id = resources.styles.add_or_get(style);
                            crate::backend::buffers::CompactInstance::from_quad(q, style_id)
                        })
                        .collect();
                trace_quad_upload(&all_mask_instances, 1, "foreground");

                // Append this call's masks to foreground_buffer through the
                // AppendWriter, which owns the per-frame cursor: successive
                // calls (main tree, then each overlay) land at non-overlapping
                // offsets and can't clobber one another. `base` is the absolute
                // start index of this write.
                let base = resources
                    .foreground_buffer
                    .append_writer(&device_ref)
                    .write(&queue, &compact_masks);

                // Rebase each coalesced set's mask_instance_start from "local
                // to all_mask_instances" to "absolute index in foreground_buffer".
                for cm in &mut coalesced_masks {
                    cm.mask_instance_start += base;
                }

                // Sync styles after mask conversion populated them
                let device_ref = self
                    .state
                    .stored_device
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let style_sync = resources
                    .styles
                    .sync(device_ref, &queue)
                    .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                if style_sync.needs_bind_group_rebuild() {
                    resources.materials_gradients_bind_group = resources
                        .sdf_pipeline
                        .create_materials_gradients_bind_group(
                            device_ref,
                            resources.materials.gpu_buffer(),
                            resources.gradients.gpu_buffer(),
                            resources.polygons.gpu_buffer(),
                            resources.styles.gpu_buffer(),
                            resources.materials.shadow_gpu_buffer(),
                        );
                }
            }
        }

        // --- Unified rendering loop: render groups in their original order ---
        // This preserves the paint order established by view_tree_render.rs,
        // interleaving non-stencil, stencil, and alpha-mask groups correctly.
        // Coalesced alpha-mask sets are rendered entirely when the first group
        // in the set is encountered; subsequent groups are skipped.
        let mut surface_cleared = !matches!(load_op, wgpu::LoadOp::Clear(_));
        let mut rendered_coalesced: std::collections::HashSet<usize> =
            std::collections::HashSet::new();
        let mut gi = 0;

        /// The isolation accumulation currently open: the target its layers add
        /// into, the scratch they flatten through, and the extent both share.
        /// At most one is open at a time — a sum's layers are consecutive in
        /// paint order and land in one band, so nothing interleaves between
        /// them (see the band-unification pass in `render_clipped_quads`).
        struct OpenSum {
            sum: u64,
            accumulation: usize,
            scratch: usize,
            width: u32,
            height: u32,
        }
        let mut open_sum: Option<OpenSum> = None;

        while gi < group_ranges.len() {
            let gr = &group_ranges[gi];

            if !filter(gr) {
                gi += 1;
                continue;
            }

            if let Some(layer) = gr.isolated_layer.clone() {
                // --- Isolated layer: group → own target, flattened → weighted sum ---
                //
                // Layers sharing a `sum` add together over transparent black and
                // the last one composites the total into the scene source-over
                // through the rounded clip. Isolation is what makes the addition
                // right: the scene beneath never enters the sum, so it is never
                // counted twice, and two weights adding to 1 reproduce identical
                // content exactly. Flattening per layer is the other half — the
                // weight scales each finished image, so content within one layer
                // never blends with itself.
                //
                // A sum with a single visible layer skips the accumulation
                // entirely and composites its scratch at the layer's weight:
                // the same arithmetic, one target and one pass cheaper. That is
                // the common case at both ends of a morph's flight.

                // Two exact-size targets per concurrent sum (scratch +
                // accumulation), for the ten concurrent morphs the
                // shared-element band allows, plus slack.
                const POOL_CAPACITY: usize = 24;

                let device = self
                    .state
                    .stored_device
                    .clone()
                    .ok_or(CompositorError::NotInitialized)?;
                let queue = self
                    .state
                    .stored_queue
                    .clone()
                    .ok_or(CompositorError::NotInitialized)?;

                // Layer extent in physical px. The origin keeps its fractional
                // part: the quad pass shifts by it through `viewport_offset`
                // and the text was pre-shifted by the logical original, so
                // rounding here would slide the glyphs off the quads.
                let [bx, by, bw, bh] = layer.bounds;
                let origin_x = bx * scale;
                let origin_y = by * scale;
                let layer_w = ((bw * scale).ceil() as u32).max(1);
                let layer_h = ((bh * scale).ceil() as u32).max(1);

                let format = {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    resources.sdf_pipeline.surface_format()
                };
                {
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    if resources.isolation_pool.is_none() {
                        resources.isolation_pool = Some(
                            crate::compositor::resources::ViewTreeTargetPool::with_capacity(
                                format,
                                POOL_CAPACITY,
                            ),
                        );
                    }
                    if resources.isolation_add.is_none() {
                        resources.isolation_add = Some(
                            resources
                                .blit_pipeline
                                .create_premult_add_variant(&device, format),
                        );
                    }
                    if resources.layer_filter_composite.is_none() {
                        resources.layer_filter_composite = Some(
                            resources
                                .blit_pipeline
                                .create_premult_composite_variant(&device, format),
                        );
                    }
                }

                // A sum's layers share an extent; reuse the open scratch rather
                // than holding a second identical target for the frame.
                let reuse = open_sum
                    .as_ref()
                    .filter(|s| s.sum == layer.sum && s.width == layer_w && s.height == layer_h)
                    .map(|s| s.scratch);
                let scratch_idx = match reuse {
                    Some(idx) => Some(idx),
                    None => {
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        resources
                            .isolation_pool
                            .as_mut()
                            .and_then(|pool| pool.acquire_exact(&device, layer_w, layer_h, 1))
                    }
                };
                let Some(scratch_idx) = scratch_idx else {
                    tracing::warn!(
                        sum = layer.sum,
                        "isolation pool exhausted; skipping a morph fragment"
                    );
                    gi += 1;
                    continue;
                };
                let scratch_view = {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let pool = resources.isolation_pool.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed("isolation pool not available".into())
                    })?;
                    pool.get(scratch_idx).view.clone()
                };

                // Flatten this layer: quads source-over into a cleared target,
                // then its glyphs over them. The clear runs even with no quads —
                // a text-only layer must not inherit the previous one's pixels.
                let mut layer_uniforms =
                    SdfFrameUniforms::without_cursor([layer_w as f32, layer_h as f32], time)
                        .with_blend_space(self.blend_space())
                        .with_debug_mode(self.state.debug_mode)
                        .with_scale(self.state.scale_factor);
                layer_uniforms.viewport_offset = [origin_x, origin_y];
                let layer_uniforms_offset = {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    resources
                        .sdf_pipeline
                        .write_frame_uniforms(&queue, &layer_uniforms)
                };
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let mut layer_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Isolated Layer Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &scratch_view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    layer_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    layer_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    layer_pass.set_bind_group(
                        2,
                        resources.sdf_pipeline.frame_uniforms_bind_group(),
                        &[layer_uniforms_offset],
                    );
                    layer_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    layer_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                    if gr.content_count() > 0 {
                        crate::compositor::texture_batching::draw_textured_instances(
                            &mut layer_pass,
                            &self.state.scaled_quad_buffer,
                            gr.content_start(),
                            gr.content_count(),
                            &resources.materials,
                            textures,
                            None,
                            resources.sdf_pipeline.dummy_texture_bind_group(),
                        );
                    }
                }

                #[cfg(feature = "text")]
                if !gr.layer_text_plain.is_empty()
                    || !gr.layer_text_styled.is_empty()
                    || !gr.layer_text_sdf.is_empty()
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    render_text_ranges_to_rtt(
                        resources,
                        &device,
                        &queue,
                        encoder,
                        &scratch_view,
                        &gr.layer_text_plain,
                        &gr.layer_text_styled,
                        &gr.layer_text_sdf,
                        self.state.text_buffer_capacity,
                        layer_w,
                        layer_h,
                    )?;
                }

                // Where the flattened layer goes: straight to the scene when it
                // is the whole sum, otherwise added into the accumulation.
                let alone = layer.last && open_sum.is_none();
                if !alone {
                    let opening = open_sum.is_none();
                    if opening {
                        let accumulation = {
                            let resources = self
                                .resources
                                .as_mut()
                                .ok_or(CompositorError::NotInitialized)?;
                            resources
                                .isolation_pool
                                .as_mut()
                                .and_then(|pool| pool.acquire_exact(&device, layer_w, layer_h, 1))
                        };
                        let Some(accumulation) = accumulation else {
                            tracing::warn!(
                                sum = layer.sum,
                                "isolation pool exhausted; skipping a morph fragment"
                            );
                            gi += 1;
                            continue;
                        };
                        open_sum = Some(OpenSum {
                            sum: layer.sum,
                            accumulation,
                            scratch: scratch_idx,
                            width: layer_w,
                            height: layer_h,
                        });
                    }
                    let Some(state) = open_sum.as_ref() else {
                        gi += 1;
                        continue;
                    };
                    let (accumulation_view, resources) = {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let pool = resources.isolation_pool.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed("isolation pool not available".into())
                        })?;
                        (pool.get(state.accumulation).view.clone(), resources)
                    };
                    let add = resources.isolation_add.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed("isolation add not initialized".into())
                    })?;
                    add.encode(
                        encoder,
                        &device,
                        &crate::backend::pipelines::PremultCompositeParams {
                            source: &scratch_view,
                            target: &accumulation_view,
                            source_rect: [0.0, 0.0, 1.0, 1.0],
                            dest_rect: [0.0, 0.0, state.width as f32, state.height as f32],
                            viewport_size: [state.width as f32, state.height as f32],
                            opacity: layer.weight,
                            clip_rect: [0.0; 4],
                            clip_corner_radii: [0.0; 4],
                            scissor_rect: None,
                            // Adding onto a cleared target yields the scaled
                            // source exactly, so the first layer opens the sum
                            // and every later one accumulates onto it.
                            clear: opening,
                        },
                    );
                }

                if layer.last {
                    let (source_view, opacity) = match open_sum.take() {
                        Some(state) => {
                            let resources = self
                                .resources
                                .as_ref()
                                .ok_or(CompositorError::NotInitialized)?;
                            let pool = resources.isolation_pool.as_ref().ok_or_else(|| {
                                CompositorError::RenderFailed("isolation pool not available".into())
                            })?;
                            (pool.get(state.accumulation).view.clone(), 1.0)
                        }
                        None => (scratch_view.clone(), layer.weight),
                    };

                    // Isolation first, clip second — the same order the filter
                    // arm composites in. Rounded corners ride the SDF mask;
                    // a square layer clips by scissor alone.
                    let rounded = layer.corner_radii.iter().any(|&r| r > 0.0);
                    let clip_rect = if rounded {
                        [bx * scale, by * scale, bw * scale, bh * scale]
                    } else {
                        [0.0; 4]
                    };
                    let clip_corner_radii = if rounded {
                        layer.corner_radii.map(|r| r * scale)
                    } else {
                        [0.0; 4]
                    };
                    let sx = origin_x.max(0.0);
                    let sy = origin_y.max(0.0);
                    let sw = (((bx + bw) * scale).min(width as f32) - sx).max(0.0);
                    let sh = (((by + bh) * scale).min(height as f32) - sy).max(0.0);
                    if sw >= 1.0 && sh >= 1.0 {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let composite =
                            resources.layer_filter_composite.as_ref().ok_or_else(|| {
                                CompositorError::RenderFailed(
                                    "layer filter composite not initialized".into(),
                                )
                            })?;
                        let first_draw = !surface_cleared;
                        surface_cleared = true;
                        composite.encode(
                            encoder,
                            &device,
                            &crate::backend::pipelines::PremultCompositeParams {
                                source: &source_view,
                                target,
                                source_rect: [0.0, 0.0, 1.0, 1.0],
                                dest_rect: [origin_x, origin_y, layer_w as f32, layer_h as f32],
                                viewport_size: [width as f32, height as f32],
                                opacity,
                                clip_rect,
                                clip_corner_radii,
                                scissor_rect: Some([
                                    sx as u32,
                                    sy as u32,
                                    sw.ceil() as u32,
                                    sh.ceil() as u32,
                                ]),
                                clear: first_draw,
                            },
                        );
                    }
                }

                gi += 1;
            } else if let Some(filter_region) = gr.filter.clone() {
                // --- Layer-filter group: subtree → RTT → filter chain → composite ---
                //
                // A filtered element isolates its subtree into one offscreen layer,
                // the chain runs over that layer, and the result composites back with
                // the inherited ancestor clip applied AT the composite ("filter first,
                // ancestor clip second"). This arm owns the group even when it also
                // carries an inherited `clip_rect`/`alpha_mask`, so it takes precedence
                // over the stencil/alpha-mask/plain arms below.
                //
                // v1 scope (honest, documented boundaries): the subtree's quads,
                // gradients, and text all render into the layer RTT; the chain runs
                // Blur, Color (the colour family — grayscale/saturate/invert/… — via
                // the premult-aware colour pass), and DropShadow segments. Remaining
                // boundary: a single stratum — a filter over a backdrop region (§5.5)
                // is deferred and logged.

                // Every filtered group takes three exact-size targets (the subtree
                // RTT plus two ping-pongs), and the pool counts targets, so this many
                // filtered groups fit in a frame. Beyond it the group is skipped with
                // a warning rather than rendered wrong.
                const MAX_FILTERED_GROUPS: usize = 4;
                const TARGETS_PER_GROUP: usize = 3;
                const POOL_CAPACITY: usize = MAX_FILTERED_GROUPS * TARGETS_PER_GROUP;

                let device = self
                    .state
                    .stored_device
                    .clone()
                    .ok_or(CompositorError::NotInitialized)?;
                let queue = self
                    .state
                    .stored_queue
                    .clone()
                    .ok_or(CompositorError::NotInitialized)?;

                let chain = &filter_region.chain;
                let segments = chain.segments();

                // Padded layer bounds in PHYSICAL px: the element box grown by the
                // chain's spatial halo (≥3σ) so the blur fades to nothing well inside
                // the RTT — nothing is clipped by the layer's own edge.
                let layer = crate::compositor::render::backdrop_subpass::RttCoordinateTransform::filter_layer(
                    &filter_region,
                    scale,
                );
                let (origin_x, origin_y) = layer.origin;
                let (rtt_w, rtt_h) = layer.target_dims;

                // The pool, blur, and composite all work at the compositor render
                // format — the format the SDF pipeline renders to, so the subtree pass
                // validates and the premult composite reads the RTT back correctly.
                let render_format = {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    resources.sdf_pipeline.surface_format()
                };
                if let Some(resources) = self.resources.as_mut() {
                    if resources.layer_filter_pool.is_none() {
                        resources.layer_filter_pool = Some(
                            crate::compositor::resources::ViewTreeTargetPool::with_capacity(
                                render_format,
                                POOL_CAPACITY,
                            ),
                        );
                    }
                    if resources.blur_pipeline.is_none() {
                        resources.blur_pipeline = Some(
                            crate::backend::pipelines::BlurPipeline::new(&device, render_format),
                        );
                    }
                    if resources.layer_filter_composite.is_none() {
                        resources.layer_filter_composite = Some(
                            resources
                                .blit_pipeline
                                .create_premult_composite_variant(&device, render_format),
                        );
                    }
                    if resources.layer_filter_color.is_none() {
                        resources.layer_filter_color = Some(
                            crate::backend::pipelines::ColorMatrixPipeline::new_premultiplied(
                                &device,
                                render_format,
                            ),
                        );
                    }
                    if resources.layer_filter_shadow.is_none() {
                        resources.layer_filter_shadow =
                            Some(crate::backend::pipelines::DropShadowPipeline::new(
                                &device,
                                render_format,
                            ));
                    }
                    if chain.needs_pyramid() && resources.layer_filter_pyramid.is_none() {
                        resources.layer_filter_pyramid =
                            Some(crate::backend::pipelines::MipPyramidPipeline::new(
                                &device,
                                render_format,
                            ));
                    }
                }

                // A progressive blur resolves from a mip pyramid, so its layer's
                // scratch targets carry the chain; every other chain works on one
                // level. All three targets match, so the ping-pong rotation below
                // never has to care which one a segment lands in.
                let mip_levels = if chain.needs_pyramid() {
                    crate::backend::pipelines::pyramid_levels(rtt_w, rtt_h)
                } else {
                    1
                };

                let cache_key = gr.filter_cache_key;
                let frame_number = self.frame_number;

                // The finished (blurred) layer to composite. A cache hit reuses the
                // stored texture and skips render + blur entirely; a miss renders the
                // subtree, runs the chain, and (when keyed) persists the result so the
                // next unchanged frame hits.
                let final_view: wgpu::TextureView = if let Some(cached) = cache_key
                    .and_then(|k| self.layer_filter_cache.get(k, rtt_w, rtt_h, frame_number))
                {
                    cached.view.clone()
                } else {
                    // Acquire the three exact-size targets (subtree RTT + two ping-pongs).
                    // Exact sizing means the RTT viewport matches its texture, so the
                    // composite samples the whole texture (source_rect = full).
                    let acquired = {
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        let pool = resources.layer_filter_pool.as_mut().ok_or_else(|| {
                            CompositorError::RenderFailed(
                                "layer filter pool not initialized".into(),
                            )
                        })?;
                        let rtt = pool.acquire_exact(&device, rtt_w, rtt_h, mip_levels);
                        let ping = pool.acquire_exact(&device, rtt_w, rtt_h, mip_levels);
                        let pong = pool.acquire_exact(&device, rtt_w, rtt_h, mip_levels);
                        rtt.zip(ping).zip(pong).map(|((a, b), c)| (a, b, c))
                    };
                    let Some((rtt_idx, ping_idx, pong_idx)) = acquired else {
                        tracing::warn!(
                            rtt_size = ?(rtt_w, rtt_h),
                            max_filtered_groups = MAX_FILTERED_GROUPS,
                            "layer filter pool exhausted; skipping filtered group"
                        );
                        gi += 1;
                        continue;
                    };

                    // Clone the views so the resources borrow drops before the passes.
                    let bufs: [ScratchLayer; 3] = {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let pool = resources.layer_filter_pool.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed("layer filter pool not available".into())
                        })?;
                        [
                            ScratchLayer::of(pool.get(rtt_idx)),
                            ScratchLayer::of(pool.get(ping_idx)),
                            ScratchLayer::of(pool.get(pong_idx)),
                        ]
                    };
                    let rtt_view = bufs[0].base.clone();

                    // --- Pass 1: render the subtree content into the RTT, stratum by stratum ---
                    // viewport_offset shifts screen coords into RTT-local space (the
                    // alpha-mask arm's mechanism); the content range's per-instance clip is
                    // the no-op sentinel, so the subtree renders unclipped and full-bleed.
                    //
                    // A backdrop quad splits the group into strata (see
                    // `ClippedGroupRange::strata`): the content beneath it draws, its
                    // backdrop composites into this RTT from the scene behind the
                    // layer, then the quad's own SDF draws on top — so the chain in
                    // Pass 2 runs over a layer whose frost has already resolved (CSS
                    // resolves `backdrop-filter` before an ancestor `filter` sees the
                    // element). A backdrop-free group is one stratum and one pass.
                    let mut rtt_uniforms =
                        SdfFrameUniforms::without_cursor([rtt_w as f32, rtt_h as f32], time)
                            .with_blend_space(self.blend_space())
                            .with_debug_mode(self.state.debug_mode)
                            .with_scale(self.state.scale_factor);
                    rtt_uniforms.viewport_offset = [origin_x, origin_y];
                    let rtt_uniforms_offset = {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        resources
                            .sdf_pipeline
                            .write_frame_uniforms(&queue, &rtt_uniforms)
                    };
                    let mut rtt_cleared = false;
                    for stratum in &gr.strata {
                        if stratum.count > 0 {
                            let resources = self
                                .resources
                                .as_ref()
                                .ok_or(CompositorError::NotInitialized)?;
                            let mut rtt_pass =
                                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                    label: Some("Layer Filter RTT Pass"),
                                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                        view: &rtt_view,
                                        resolve_target: None,
                                        ops: wgpu::Operations {
                                            load: if rtt_cleared {
                                                wgpu::LoadOp::Load
                                            } else {
                                                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                                            },
                                            store: wgpu::StoreOp::Store,
                                        },
                                        depth_slice: None,
                                    })],
                                    depth_stencil_attachment: None,
                                    timestamp_writes: None,
                                    occlusion_query_set: None,
                                    multiview_mask: None,
                                });
                            rtt_cleared = true;
                            rtt_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                            rtt_pass.set_bind_group(
                                1,
                                &resources.materials_gradients_bind_group,
                                &[],
                            );
                            rtt_pass.set_bind_group(
                                2,
                                resources.sdf_pipeline.frame_uniforms_bind_group(),
                                &[rtt_uniforms_offset],
                            );
                            rtt_pass.set_vertex_buffer(
                                0,
                                resources.sdf_pipeline.vertex_buffer().slice(..),
                            );
                            rtt_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                            crate::compositor::texture_batching::draw_textured_instances(
                                &mut rtt_pass,
                                &self.state.scaled_quad_buffer,
                                stratum.start,
                                stratum.count,
                                &resources.materials,
                                textures,
                                None,
                                resources.sdf_pipeline.dummy_texture_bind_group(),
                            );
                        }

                        if !stratum.backdrop_regions.is_empty() {
                            // A glass card is usually its group's first quad, so the
                            // first stratum is empty: the composite must still land
                            // on a cleared layer, and the next content pass must load
                            // over it rather than wipe it.
                            if !rtt_cleared {
                                clear_to_transparent(encoder, &rtt_view, "Layer Filter RTT Clear");
                                rtt_cleared = true;
                            }
                            let resources = self
                                .resources
                                .as_mut()
                                .ok_or(CompositorError::NotInitialized)?;
                            let source_view = resources
                                .clipped_scene_target
                                .as_ref()
                                .ok_or(CompositorError::NotInitialized)?
                                .view
                                .clone();
                            crate::compositor::render::backdrop_subpass::run_backdrop_sub_pass(
                                resources,
                                &device,
                                &queue,
                                encoder,
                                &stratum.backdrop_regions,
                                &stratum.region_indices,
                                &source_view,
                                self.state.physical_size,
                                crate::compositor::render::backdrop_subpass::BackdropCompositeTarget::Rtt {
                                    view: &rtt_view,
                                    transform: layer,
                                },
                                time,
                                scale,
                            )?;
                        }
                    }
                    // A layer holding only text (a standalone blurred label) drew
                    // nothing above; its text pass loads over a cleared layer.
                    if !rtt_cleared {
                        clear_to_transparent(encoder, &rtt_view, "Layer Filter RTT Clear");
                    }

                    // --- Pass 1.5: render the subtree's text into the RTT ---
                    // The layer's glyphs — accumulated in RTT-local space during the
                    // filtered-text phase — draw over the quads and *before* the blur,
                    // so text blurs with the layer instead of landing sharp on top.
                    // Loads over the quad pass; uses a per-layer uniform so the RTT's
                    // viewport doesn't clobber the main text pass's (deferred writes).
                    #[cfg(feature = "text")]
                    if !gr.filter_text_plain.is_empty()
                        || !gr.filter_text_styled.is_empty()
                        || !gr.filter_text_sdf.is_empty()
                    {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        render_text_ranges_to_rtt(
                            resources,
                            &device,
                            &queue,
                            encoder,
                            &rtt_view,
                            &gr.filter_text_plain,
                            &gr.filter_text_styled,
                            &gr.filter_text_sdf,
                            self.state.text_buffer_capacity,
                            rtt_w,
                            rtt_h,
                        )?;
                    }

                    // --- Pass 2: run the chain over three fungible scratch targets ---
                    // `cur` indexes the buffer holding the latest result; every pass
                    // reads it and writes a *different* free target — you can't sample
                    // and render the same texture — rotating `(i + 1) % 3` so any
                    // Blur/Color/DropShadow ordering stays valid (a Blur is two passes,
                    // H then V; a Color is one premult-aware matrix pass; a DropShadow
                    // is a Blur plus one composite-under pass). A single Blur still
                    // walks rtt → ping → pong exactly as before. The per-encode uniform
                    // isolation lets multiple stages (and multiple filtered groups) in
                    // one frame keep their own params under wgpu's deferred writes.
                    let mut cur = 0usize;
                    for segment in &segments {
                        match segment {
                            crate::api::FilterSegment::Blur(sigma) => {
                                let mid = (cur + 1) % bufs.len();
                                let out = (mid + 1) % bufs.len();
                                let resources = self
                                    .resources
                                    .as_ref()
                                    .ok_or(CompositorError::NotInitialized)?;
                                let blur = resources.blur_pipeline.as_ref().ok_or_else(|| {
                                    CompositorError::RenderFailed(
                                        "blur pipeline not initialized".into(),
                                    )
                                })?;
                                let sigma_px = sigma * scale;
                                blur.encode_horizontal_pass(
                                    encoder,
                                    &device,
                                    &crate::backend::pipelines::BlurPassParams {
                                        source: &bufs[cur].base,
                                        target: &bufs[mid].base,
                                        width: rtt_w,
                                        height: rtt_h,
                                        sigma: sigma_px,
                                        filter_space: chain.filter_space,
                                    },
                                );
                                blur.encode_vertical_pass(
                                    encoder,
                                    &device,
                                    &crate::backend::pipelines::BlurPassParams {
                                        source: &bufs[mid].base,
                                        target: &bufs[out].base,
                                        width: rtt_w,
                                        height: rtt_h,
                                        sigma: sigma_px,
                                        filter_space: chain.filter_space,
                                    },
                                );
                                cur = out;
                            }
                            crate::api::FilterSegment::Color(matrix) => {
                                // A literal neutral op (`brightness(1.0)`, `saturate(1.0)`,
                                // …) folds to exact identity — skip its no-op pass and
                                // keep `cur` where it is. Otherwise apply the matrix on
                                // straight colour via the premult-aware pass.
                                if matrix.is_identity() {
                                    continue;
                                }
                                let target = (cur + 1) % bufs.len();
                                let resources = self
                                    .resources
                                    .as_ref()
                                    .ok_or(CompositorError::NotInitialized)?;
                                let color =
                                    resources.layer_filter_color.as_ref().ok_or_else(|| {
                                        CompositorError::RenderFailed(
                                            "layer filter colour pipeline not initialized".into(),
                                        )
                                    })?;
                                color.encode(
                                    encoder,
                                    &device,
                                    &crate::backend::pipelines::ColorMatrixParams {
                                        source: &bufs[cur].base,
                                        target: &bufs[target].base,
                                        matrix,
                                        clear: true,
                                        filter_space: chain.filter_space,
                                    },
                                );
                                cur = target;
                            }
                            crate::api::FilterSegment::ProgressiveBlur { sigma, ramp } => {
                                // Build the working buffer's own mip chain, then resolve
                                // into the next target at a level of detail chosen per
                                // pixel by the ramp. The ramp is authored in element
                                // fractions; the element sits inside the padded RTT at
                                // the spatial-padding offset.
                                let out = (cur + 1) % bufs.len();
                                let resources = self
                                    .resources
                                    .as_ref()
                                    .ok_or(CompositorError::NotInitialized)?;
                                let pyramid =
                                    resources.layer_filter_pyramid.as_ref().ok_or_else(|| {
                                        CompositorError::RenderFailed(
                                            "layer filter pyramid pipeline not initialized".into(),
                                        )
                                    })?;
                                let source = bufs[cur].pyramid(rtt_w, rtt_h);
                                pyramid.encode_downsample_chain(
                                    encoder,
                                    &device,
                                    source,
                                    chain.filter_space,
                                );
                                let [bx, by, bw, bh] = filter_region.bounds;
                                pyramid.encode_resolve(
                                    encoder,
                                    &device,
                                    &crate::backend::pipelines::PyramidResolveParams {
                                        source,
                                        target: &bufs[out].base,
                                        ramp: *ramp,
                                        element_origin: [
                                            bx * scale - origin_x,
                                            by * scale - origin_y,
                                        ],
                                        element_size: [bw * scale, bh * scale],
                                        sigma_px: sigma * scale,
                                        variance_scale:
                                            crate::backend::pipelines::PYRAMID_VARIANCE_SCALE,
                                        filter_space: chain.filter_space,
                                    },
                                );
                                cur = out;
                            }
                            crate::api::FilterSegment::DropShadow {
                                offset,
                                blur,
                                color,
                            } => {
                                // Blur the working buffer's alpha (σ = blur/2, the
                                // box-shadow convention drop-shadow inherits), offset
                                // it, tint it, and composite the content OVER it. The
                                // Gaussian runs on the whole premultiplied buffer, so
                                // its alpha channel *is* the blurred coverage — the
                                // content at `cur` survives untouched because the H/V
                                // passes write the other two targets. Three scratch
                                // buffers therefore suffice: by composite time the H
                                // intermediate is dead (the V pass consumed it), so it
                                // becomes the composite target — distinct from both
                                // sources (content at `cur`, blurred at `out`). A
                                // zero-blur (hard) shadow skips the Gaussian and cuts
                                // the shadow from the content's own alpha.
                                let target = (cur + 1) % bufs.len();
                                let sigma_px = (blur.max(0.0) / 2.0) * scale;
                                let blurred = if sigma_px > 0.0 {
                                    let out = (target + 1) % bufs.len();
                                    let resources = self
                                        .resources
                                        .as_ref()
                                        .ok_or(CompositorError::NotInitialized)?;
                                    let blur_pipeline =
                                        resources.blur_pipeline.as_ref().ok_or_else(|| {
                                            CompositorError::RenderFailed(
                                                "blur pipeline not initialized".into(),
                                            )
                                        })?;
                                    blur_pipeline.encode_horizontal_pass(
                                        encoder,
                                        &device,
                                        &crate::backend::pipelines::BlurPassParams {
                                            source: &bufs[cur].base,
                                            target: &bufs[target].base,
                                            width: rtt_w,
                                            height: rtt_h,
                                            sigma: sigma_px,
                                            filter_space: chain.filter_space,
                                        },
                                    );
                                    blur_pipeline.encode_vertical_pass(
                                        encoder,
                                        &device,
                                        &crate::backend::pipelines::BlurPassParams {
                                            source: &bufs[target].base,
                                            target: &bufs[out].base,
                                            width: rtt_w,
                                            height: rtt_h,
                                            sigma: sigma_px,
                                            filter_space: chain.filter_space,
                                        },
                                    );
                                    out
                                } else {
                                    cur
                                };
                                let resources = self
                                    .resources
                                    .as_ref()
                                    .ok_or(CompositorError::NotInitialized)?;
                                let shadow =
                                    resources.layer_filter_shadow.as_ref().ok_or_else(|| {
                                        CompositorError::RenderFailed(
                                            "layer filter shadow pipeline not initialized".into(),
                                        )
                                    })?;
                                shadow.encode(
                                    encoder,
                                    &device,
                                    &crate::backend::pipelines::DropShadowParams {
                                        blurred: &bufs[blurred].base,
                                        content: &bufs[cur].base,
                                        target: &bufs[target].base,
                                        width: rtt_w,
                                        height: rtt_h,
                                        offset: [offset[0] * scale, offset[1] * scale],
                                        color: [color.r, color.g, color.b, color.a],
                                        filter_space: chain.filter_space,
                                    },
                                );
                                cur = target;
                            }
                        }
                    }
                    let current = bufs[cur].base.clone();

                    // Persist the finished layer for later frames (keyed groups only):
                    // copy the blurred result into a cross-frame cache texture, which
                    // the next unchanged frame composites directly via the hit path.
                    if let Some(k) = cache_key {
                        let persistent = self.layer_filter_cache.allocate(
                            &device,
                            render_format,
                            k,
                            rtt_w,
                            rtt_h,
                            frame_number,
                        );
                        let persistent_view = persistent.view.clone();
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        resources.blit_pipeline.encode_copy_opaque_isolated(
                            encoder,
                            &queue,
                            &device,
                            &crate::backend::pipelines::BlitCopyParams {
                                source: &current,
                                target: &persistent_view,
                                viewport_width: rtt_w,
                                viewport_height: rtt_h,
                                tint: [1.0; 4],
                                clear: true,
                                scissor_rect: None,
                                source_rect: None,
                                corner_radii: [0.0; 4],
                                dest_rect: None,
                            },
                        );
                        persistent_view
                    } else {
                        current
                    }
                };

                // --- Pass 3: composite the filtered layer back into the scene ---
                // The inherited ancestor clip is applied HERE, after the blur: a
                // rounded alpha mask → SDF clip_rect/radii; a sharp clip_rect → scissor.
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let composite = resources.layer_filter_composite.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed(
                            "layer filter composite not initialized".into(),
                        )
                    })?;
                    let (clip_rect, clip_corner_radii) = match gr.alpha_mask.as_ref() {
                        Some(m) => (
                            [
                                m.bounds[0] * scale,
                                m.bounds[1] * scale,
                                m.bounds[2] * scale,
                                m.bounds[3] * scale,
                            ],
                            [
                                m.corner_radii[0] * scale,
                                m.corner_radii[1] * scale,
                                m.corner_radii[2] * scale,
                                m.corner_radii[3] * scale,
                            ],
                        ),
                        None => ([0.0; 4], [0.0; 4]),
                    };
                    let scissor_rect = gr.clip_rect.map(|[x, y, w, h]| {
                        [
                            (x * scale).max(0.0) as u32,
                            (y * scale).max(0.0) as u32,
                            (w * scale).ceil() as u32,
                            (h * scale).ceil() as u32,
                        ]
                    });
                    let first_draw = !surface_cleared;
                    surface_cleared = true;
                    composite.encode(
                        encoder,
                        &device,
                        &crate::backend::pipelines::PremultCompositeParams {
                            source: &final_view,
                            target,
                            source_rect: [0.0, 0.0, 1.0, 1.0],
                            dest_rect: [origin_x, origin_y, rtt_w as f32, rtt_h as f32],
                            viewport_size: [width as f32, height as f32],
                            opacity: 1.0,
                            clip_rect,
                            clip_corner_radii,
                            scissor_rect,
                            clear: first_draw,
                        },
                    );
                }

                gi += 1;
            } else if gr.has_stencil && needs_stencil && gr.stencil_count > 0 {
                // --- Stencil-clipped group ---
                // Ensure surface is cleared before stencil passes (they use LoadOp::Load on color)
                if !surface_cleared {
                    let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Surface Clear"),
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
                        multiview_mask: None,
                    });
                    surface_cleared = true;
                }

                // Pass 1: Clear stencil and write clip shapes
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let stencil_write = resources.sdf_stencil_write.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed(
                            "stencil write pipeline not initialized".into(),
                        )
                    })?;
                    let ds = resources.clip_stencil_buffer.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed("clip stencil buffer not initialized".into())
                    })?;

                    tracing::debug!(
                        stencil_start = gr.stencil_start,
                        stencil_count = gr.stencil_count,
                        content_start = gr.content_start(),
                        content_count = gr.content_count(),
                        clip_rect = ?gr.clip_rect,
                        stencil_buf = ?(ds.width, ds.height),
                        viewport = ?(width, height),
                        "Stencil clip group rendering"
                    );

                    #[cfg(feature = "gpu-profiler")]
                    let query = self
                        .gpu_timestamps
                        .as_ref()
                        .map(|ts| ts.begin_pass_query("clipped_stencil_write", encoder));
                    #[cfg(feature = "gpu-profiler")]
                    let timestamp_writes = query
                        .as_ref()
                        .and_then(|q| q.render_pass_timestamp_writes());

                    let mut stencil_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Stencil Write Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: Some(ds.as_stencil_attachment(true)),
                        timestamp_writes: {
                            #[cfg(feature = "gpu-profiler")]
                            {
                                timestamp_writes
                            }
                            #[cfg(not(feature = "gpu-profiler"))]
                            {
                                None
                            }
                        },
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });

                    stencil_pass.set_pipeline(stencil_write.pipeline());
                    stencil_pass.set_stencil_reference(stencil_write.stencil_reference());
                    stencil_pass.set_bind_group(
                        0,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                        &[],
                    );
                    stencil_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    stencil_pass.set_bind_group(
                        2,
                        resources.sdf_pipeline.frame_uniforms_bind_group(),
                        &[frame_uniforms_offset],
                    );
                    stencil_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    stencil_pass.set_vertex_buffer(1, resources.background_buffer.slice());

                    stencil_pass.draw(0..6, gr.stencil_start..gr.stencil_start + gr.stencil_count);
                    drop(stencil_pass);

                    #[cfg(feature = "gpu-profiler")]
                    if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
                        ts.end_query(encoder, query);
                    }
                }

                if gr.has_backdrop() {
                    // Per-stratum rendering with interleaved backdrop sub-passes.
                    // The stencil buffer persists across all strata — written once
                    // in Pass 1 above, never cleared between stratum boundaries.
                    for stratum in &gr.strata {
                        if stratum.count > 0 {
                            let resources = self
                                .resources
                                .as_ref()
                                .ok_or(CompositorError::NotInitialized)?;
                            let stencil_test =
                                resources.sdf_stencil_test.as_ref().ok_or_else(|| {
                                    CompositorError::RenderFailed(
                                        "stencil test pipeline not initialized".into(),
                                    )
                                })?;
                            let ds = resources.clip_stencil_buffer.as_ref().ok_or_else(|| {
                                CompositorError::RenderFailed(
                                    "clip stencil buffer not initialized".into(),
                                )
                            })?;

                            let mut content_pass =
                                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                    label: Some("Lumina Stencil Backdrop Stratum Pass"),
                                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                        view: target,
                                        resolve_target: None,
                                        ops: wgpu::Operations {
                                            load: wgpu::LoadOp::Load,
                                            store: wgpu::StoreOp::Store,
                                        },
                                        depth_slice: None,
                                    })],
                                    depth_stencil_attachment: Some(ds.as_stencil_attachment(false)),
                                    timestamp_writes: None,
                                    occlusion_query_set: None,
                                    multiview_mask: None,
                                });

                            content_pass.set_pipeline(stencil_test.pipeline());
                            content_pass.set_stencil_reference(stencil_test.stencil_reference());
                            content_pass.set_bind_group(
                                1,
                                &resources.materials_gradients_bind_group,
                                &[],
                            );
                            content_pass.set_bind_group(
                                2,
                                resources.sdf_pipeline.frame_uniforms_bind_group(),
                                &[frame_uniforms_offset],
                            );
                            content_pass.set_vertex_buffer(
                                0,
                                resources.sdf_pipeline.vertex_buffer().slice(..),
                            );
                            content_pass.set_vertex_buffer(1, resources.background_buffer.slice());

                            crate::compositor::texture_batching::draw_textured_instances(
                                &mut content_pass,
                                &self.state.scaled_quad_buffer,
                                stratum.start,
                                stratum.count,
                                &resources.materials,
                                textures,
                                None,
                                resources.sdf_pipeline.dummy_texture_bind_group(),
                            );
                            drop(content_pass);
                        }

                        if !stratum.backdrop_regions.is_empty() {
                            let clip_rect_phys = gr.clip_rect.map(|[x, y, w, h]| {
                                [
                                    (x * scale) as u32,
                                    (y * scale) as u32,
                                    (w * scale).ceil() as u32,
                                    (h * scale).ceil() as u32,
                                ]
                            });

                            let device_arc = self
                                .state
                                .stored_device
                                .clone()
                                .ok_or(CompositorError::NotInitialized)?;
                            let queue_arc = self
                                .state
                                .stored_queue
                                .clone()
                                .ok_or(CompositorError::NotInitialized)?;
                            let resources = self
                                .resources
                                .as_mut()
                                .ok_or(CompositorError::NotInitialized)?;
                            let stencil_view = resources
                                .clip_stencil_buffer
                                .as_ref()
                                .ok_or_else(|| {
                                    CompositorError::RenderFailed(
                                        "clip stencil buffer not initialized".into(),
                                    )
                                })?
                                .view
                                .clone();
                            let source_view = resources
                                .clipped_scene_target
                                .as_ref()
                                .ok_or(CompositorError::NotInitialized)?
                                .view
                                .clone();
                            let (source_w, source_h) = self.state.physical_size;

                            crate::compositor::render::backdrop_subpass::run_backdrop_sub_pass(
                                resources,
                                &device_arc,
                                &queue_arc,
                                encoder,
                                &stratum.backdrop_regions,
                                &stratum.region_indices,
                                &source_view,
                                (source_w, source_h),
                                crate::compositor::render::backdrop_subpass::BackdropCompositeTarget::Scene {
                                    view: target,
                                    physical_dims: (width, height),
                                    clip_rect: clip_rect_phys,
                                    stencil_test: Some(crate::compositor::render::backdrop_subpass::StencilTestParams {
                                        depth_stencil_view: &stencil_view,
                                        stencil_reference: 1,
                                    }),
                                },
                                time,
                                scale,
                            )?;
                        }
                    }
                } else {
                    // Pass 2: Render content with stencil test (single-shot, no backdrop)
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let stencil_test = resources.sdf_stencil_test.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed(
                            "stencil test pipeline not initialized".into(),
                        )
                    })?;
                    let ds = resources.clip_stencil_buffer.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed("clip stencil buffer not initialized".into())
                    })?;

                    #[cfg(feature = "gpu-profiler")]
                    let query = self
                        .gpu_timestamps
                        .as_ref()
                        .map(|ts| ts.begin_pass_query("clipped_stencil_test", encoder));
                    #[cfg(feature = "gpu-profiler")]
                    let timestamp_writes = query
                        .as_ref()
                        .and_then(|q| q.render_pass_timestamp_writes());

                    let mut content_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Stencil Test Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: Some(ds.as_stencil_attachment(false)),
                        timestamp_writes: {
                            #[cfg(feature = "gpu-profiler")]
                            {
                                timestamp_writes
                            }
                            #[cfg(not(feature = "gpu-profiler"))]
                            {
                                None
                            }
                        },
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });

                    content_pass.set_pipeline(stencil_test.pipeline());
                    content_pass.set_stencil_reference(stencil_test.stencil_reference());
                    content_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    content_pass.set_bind_group(
                        2,
                        resources.sdf_pipeline.frame_uniforms_bind_group(),
                        &[frame_uniforms_offset],
                    );
                    content_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    content_pass.set_vertex_buffer(1, resources.background_buffer.slice());

                    crate::compositor::texture_batching::draw_textured_instances(
                        &mut content_pass,
                        &self.state.scaled_quad_buffer,
                        gr.content_start(),
                        gr.content_count(),
                        &resources.materials,
                        textures,
                        None,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                    );
                    drop(content_pass);

                    #[cfg(feature = "gpu-profiler")]
                    if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
                        ts.end_query(encoder, query);
                    }
                }

                gi += 1;
            } else if gr.has_alpha_mask {
                // --- Alpha-masked group (coalesced or standalone) ---
                // Look up the coalesced set this group belongs to.
                if let Some(&coalesced_idx) = group_to_coalesced.get(&gi) {
                    if rendered_coalesced.contains(&coalesced_idx) {
                        // Already rendered as part of a coalesced set — skip.
                        gi += 1;
                        continue;
                    }
                    rendered_coalesced.insert(coalesced_idx);

                    // Alpha mask blits composite onto existing content — do NOT
                    // pre-clear the surface here. The masked blit's blend mode
                    // handles transparency correctly: masked-out regions remain
                    // untouched (preserving whatever was already drawn or the
                    // initial transparent state). Pre-clearing to the clear color
                    // would fill corners with that color instead of transparency.
                    let first_blit = !surface_cleared;
                    surface_cleared = true;

                    let coalesced = &coalesced_masks[coalesced_idx];

                    let device = self
                        .state
                        .stored_device
                        .clone()
                        .ok_or(CompositorError::NotInitialized)?;
                    let queue = self
                        .state
                        .stored_queue
                        .clone()
                        .ok_or(CompositorError::NotInitialized)?;

                    // Clone RTT views and pool dimensions upfront so the immutable
                    // resources borrow can be dropped before taking &mut for
                    // backdrop sub-passes.
                    let (rtt_view, mask_view, tex_w, tex_h) = {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let pool_target = resources
                            .alpha_mask_pool
                            .as_ref()
                            .ok_or_else(|| {
                                CompositorError::RenderFailed(
                                    "alpha mask pool not available".into(),
                                )
                            })?
                            .get(coalesced.target_idx);
                        (
                            pool_target.rtt_view.clone(),
                            pool_target.mask_view.clone(),
                            pool_target.width,
                            pool_target.height,
                        )
                    };

                    // --- Pass 1: Render content groups into RTT ---
                    // When any group has backdrop regions, we use per-stratum
                    // rendering: each stratum gets its own render pass so the
                    // encoder can be released for backdrop sub-passes between
                    // strata. Otherwise the original single-pass fast path applies.
                    let mut rtt_uniforms = SdfFrameUniforms::without_cursor(
                        [coalesced.mask_w as f32, coalesced.mask_h as f32],
                        time,
                    )
                    .with_blend_space(self.blend_space())
                    .with_debug_mode(self.state.debug_mode)
                    .with_scale(self.state.scale_factor);
                    rtt_uniforms.viewport_offset =
                        [coalesced.mask_x as f32, coalesced.mask_y as f32];
                    let rtt_uniforms_offset = {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        resources
                            .sdf_pipeline
                            .write_frame_uniforms(&queue, &rtt_uniforms)
                    };

                    let any_has_backdrop = coalesced
                        .group_indices
                        .iter()
                        .any(|&cgi| group_ranges[cgi].has_backdrop());

                    if any_has_backdrop {
                        // Per-stratum with interleaved backdrop sub-passes.
                        let mut rtt_cleared = false;

                        for &content_gi in &coalesced.group_indices {
                            let content_gr = &group_ranges[content_gi];

                            for stratum in &content_gr.strata {
                                if stratum.count > 0 {
                                    let load = if rtt_cleared {
                                        wgpu::LoadOp::Load
                                    } else {
                                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                                    };
                                    rtt_cleared = true;

                                    let resources = self
                                        .resources
                                        .as_ref()
                                        .ok_or(CompositorError::NotInitialized)?;
                                    let mut rtt_pass =
                                        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                            label: Some("Alpha Mask RTT Stratum Pass (coalesced)"),
                                            color_attachments: &[Some(
                                                wgpu::RenderPassColorAttachment {
                                                    view: &rtt_view,
                                                    resolve_target: None,
                                                    ops: wgpu::Operations {
                                                        load,
                                                        store: wgpu::StoreOp::Store,
                                                    },
                                                    depth_slice: None,
                                                },
                                            )],
                                            depth_stencil_attachment: None,
                                            timestamp_writes: None,
                                            occlusion_query_set: None,
                                            multiview_mask: None,
                                        });

                                    rtt_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                                    rtt_pass.set_bind_group(
                                        1,
                                        &resources.materials_gradients_bind_group,
                                        &[],
                                    );
                                    rtt_pass.set_bind_group(
                                        2,
                                        resources.sdf_pipeline.frame_uniforms_bind_group(),
                                        &[rtt_uniforms_offset],
                                    );
                                    rtt_pass.set_vertex_buffer(
                                        0,
                                        resources.sdf_pipeline.vertex_buffer().slice(..),
                                    );
                                    rtt_pass
                                        .set_vertex_buffer(1, resources.background_buffer.slice());

                                    // Apply clip_rect as scissor within the RTT viewport.
                                    // Pool textures may be larger than mask dimensions (power-of-2
                                    // rounding). The SDF shader maps NDC to the full attachment, so
                                    // mask-space coordinates must be scaled by pool/mask ratio to get
                                    // correct texture-space scissor positions.
                                    if let Some([x, y, w, h]) = content_gr.clip_rect {
                                        let scale_x = tex_w as f32 / coalesced.mask_w as f32;
                                        let scale_y = tex_h as f32 / coalesced.mask_h as f32;
                                        let sx = (((x * scale) - coalesced.mask_x as f32) * scale_x)
                                            .max(0.0)
                                            as u32;
                                        let sy = (((y * scale) - coalesced.mask_y as f32) * scale_y)
                                            .max(0.0)
                                            as u32;
                                        let sw = ((w * scale) * scale_x).ceil() as u32;
                                        let sh = ((h * scale) * scale_y).ceil() as u32;

                                        if let Some((cx, cy, cw, ch)) =
                                            super::clamp_scissor_rect(sx, sy, sw, sh, tex_w, tex_h)
                                        {
                                            rtt_pass.set_scissor_rect(cx, cy, cw, ch);
                                        } else {
                                            drop(rtt_pass);
                                            continue;
                                        }
                                    } else {
                                        rtt_pass.set_scissor_rect(0, 0, tex_w, tex_h);
                                    }

                                    crate::compositor::texture_batching::draw_textured_instances(
                                        &mut rtt_pass,
                                        &self.state.scaled_quad_buffer,
                                        stratum.start,
                                        stratum.count,
                                        &resources.materials,
                                        textures,
                                        None,
                                        resources.sdf_pipeline.dummy_texture_bind_group(),
                                    );
                                    drop(rtt_pass);
                                }

                                if !stratum.backdrop_regions.is_empty() {
                                    // Ensure the RTT is cleared before the first
                                    // backdrop composite. Without this, a stratum
                                    // with count=0 (no content before the first
                                    // backdrop quad) would leave the RTT uninitialized,
                                    // and the next stratum's content pass would wipe
                                    // the blur composite with its Clear.
                                    if !rtt_cleared {
                                        let _clear = encoder.begin_render_pass(
                                            &wgpu::RenderPassDescriptor {
                                                label: Some("Alpha Mask RTT Clear (pre-backdrop)"),
                                                color_attachments: &[Some(
                                                    wgpu::RenderPassColorAttachment {
                                                        view: &rtt_view,
                                                        resolve_target: None,
                                                        ops: wgpu::Operations {
                                                            load: wgpu::LoadOp::Clear(
                                                                wgpu::Color::TRANSPARENT,
                                                            ),
                                                            store: wgpu::StoreOp::Store,
                                                        },
                                                        depth_slice: None,
                                                    },
                                                )],
                                                depth_stencil_attachment: None,
                                                timestamp_writes: None,
                                                occlusion_query_set: None,
                                                multiview_mask: None,
                                            },
                                        );
                                        rtt_cleared = true;
                                    }

                                    let resources = self
                                        .resources
                                        .as_mut()
                                        .ok_or(CompositorError::NotInitialized)?;
                                    let source_view = resources
                                        .clipped_scene_target
                                        .as_ref()
                                        .ok_or(CompositorError::NotInitialized)?
                                        .view
                                        .clone();
                                    let (source_w, source_h) = self.state.physical_size;

                                    let transform = crate::compositor::render::backdrop_subpass::RttCoordinateTransform::alpha_mask_pool_px(
                                        (coalesced.mask_x, coalesced.mask_y),
                                        (coalesced.mask_w, coalesced.mask_h),
                                    );
                                    debug_assert_eq!(
                                        transform.target_dims,
                                        (tex_w, tex_h),
                                        "alpha-mask pool texture size must match the prepared uniforms"
                                    );

                                    crate::compositor::render::backdrop_subpass::run_backdrop_sub_pass(
                                        resources,
                                        &device,
                                        &queue,
                                        encoder,
                                        &stratum.backdrop_regions,
                                        &stratum.region_indices,
                                        &source_view,
                                        (source_w, source_h),
                                        crate::compositor::render::backdrop_subpass::BackdropCompositeTarget::Rtt {
                                            view: &rtt_view,
                                            transform,
                                        },
                                        time,
                                        scale,
                                    )?;
                                }
                            }
                        }

                        // Ensure RTT was cleared even if all strata had zero content.
                        if !rtt_cleared {
                            let _clear_pass =
                                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                    label: Some("Alpha Mask RTT Clear (coalesced)"),
                                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                        view: &rtt_view,
                                        resolve_target: None,
                                        ops: wgpu::Operations {
                                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                            store: wgpu::StoreOp::Store,
                                        },
                                        depth_slice: None,
                                    })],
                                    depth_stencil_attachment: None,
                                    timestamp_writes: None,
                                    occlusion_query_set: None,
                                    multiview_mask: None,
                                });
                        }
                    } else {
                        // Fast path: no backdrop in any group — single pass for all content.
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let mut rtt_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("Alpha Mask RTT Pass (coalesced)"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &rtt_view,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                    store: wgpu::StoreOp::Store,
                                },
                                depth_slice: None,
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: None,
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });

                        rtt_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                        rtt_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                        rtt_pass.set_bind_group(
                            2,
                            resources.sdf_pipeline.frame_uniforms_bind_group(),
                            &[rtt_uniforms_offset],
                        );
                        rtt_pass
                            .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                        rtt_pass.set_vertex_buffer(1, resources.background_buffer.slice());

                        // Draw each group's content with its own scissor rect.
                        // Note: pool textures may be larger than mask dimensions
                        // (power-of-2 rounding). When no clip_rect is set, we must
                        // NOT scissor to mask_w x mask_h — the SDF shader maps NDC
                        // to the full attachment, so the shape fills the entire texture.
                        // Scissoring to mask dimensions would clip the shape.
                        for &content_gi in &coalesced.group_indices {
                            let content_gr = &group_ranges[content_gi];

                            if let Some([x, y, w, h]) = content_gr.clip_rect {
                                let scale_x = tex_w as f32 / coalesced.mask_w as f32;
                                let scale_y = tex_h as f32 / coalesced.mask_h as f32;
                                let sx = (((x * scale) - coalesced.mask_x as f32) * scale_x)
                                    .max(0.0) as u32;
                                let sy = (((y * scale) - coalesced.mask_y as f32) * scale_y)
                                    .max(0.0) as u32;
                                let sw = ((w * scale) * scale_x).ceil() as u32;
                                let sh = ((h * scale) * scale_y).ceil() as u32;

                                if let Some((cx, cy, cw, ch)) =
                                    super::clamp_scissor_rect(sx, sy, sw, sh, tex_w, tex_h)
                                {
                                    rtt_pass.set_scissor_rect(cx, cy, cw, ch);
                                } else {
                                    continue;
                                }
                            } else {
                                rtt_pass.set_scissor_rect(0, 0, tex_w, tex_h);
                            }

                            crate::compositor::texture_batching::draw_textured_instances(
                                &mut rtt_pass,
                                &self.state.scaled_quad_buffer,
                                content_gr.content_start(),
                                content_gr.content_count(),
                                &resources.materials,
                                textures,
                                None,
                                resources.sdf_pipeline.dummy_texture_bind_group(),
                            );
                        }
                    }

                    // --- Pass 2: Render mask shape (once) ---
                    let mask_uniforms = SdfFrameUniforms::without_cursor(
                        [coalesced.mask_w as f32, coalesced.mask_h as f32],
                        time,
                    )
                    .with_blend_space(self.blend_space())
                    .with_debug_mode(self.state.debug_mode)
                    .with_scale(self.state.scale_factor);
                    let mask_uniforms_offset = {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        resources
                            .sdf_pipeline
                            .write_frame_uniforms(&queue, &mask_uniforms)
                    };

                    {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let mask_write_pipeline =
                            resources.sdf_mask_write.as_ref().ok_or_else(|| {
                                CompositorError::RenderFailed(
                                    "mask write pipeline not initialized".into(),
                                )
                            })?;

                        let mut mask_pass =
                            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("Alpha Mask Write Pass"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: &mask_view,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                        store: wgpu::StoreOp::Store,
                                    },
                                    depth_slice: None,
                                })],
                                depth_stencil_attachment: None,
                                timestamp_writes: None,
                                occlusion_query_set: None,
                                multiview_mask: None,
                            });

                        mask_pass.set_pipeline(mask_write_pipeline.pipeline());
                        mask_pass.set_bind_group(
                            0,
                            resources.sdf_pipeline.dummy_texture_bind_group(),
                            &[],
                        );
                        mask_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                        mask_pass.set_bind_group(
                            2,
                            resources.sdf_pipeline.frame_uniforms_bind_group(),
                            &[mask_uniforms_offset],
                        );
                        mask_pass
                            .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                        mask_pass.set_vertex_buffer(1, resources.foreground_buffer.slice());
                        mask_pass.draw(
                            0..6,
                            coalesced.mask_instance_start
                                ..coalesced.mask_instance_start + coalesced.mask_instance_count,
                        );
                    }

                    // --- Pass 3: Blit (once) ---
                    {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let masked_blit = resources.masked_blit.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed(
                                "masked blit pipeline not initialized".into(),
                            )
                        })?;
                        masked_blit.encode(
                            encoder,
                            &device,
                            &crate::backend::pipelines::MaskedBlitParams {
                                source: &rtt_view,
                                mask: &mask_view,
                                target,
                                source_rect: [0.0, 0.0, 1.0, 1.0],
                                dest_rect: [
                                    coalesced.mask_x as f32,
                                    coalesced.mask_y as f32,
                                    coalesced.mask_w as f32,
                                    coalesced.mask_h as f32,
                                ],
                                viewport_size: [width as f32, height as f32],
                                opacity: 1.0,
                                corner_radii: [0.0; 4],
                                clear: first_blit,
                            },
                        );
                    }
                }

                gi += 1;
            } else if !gr.has_stencil && !gr.has_alpha_mask && gr.has_backdrop() {
                // --- Multi-stratum plain group: per-stratum dispatch ---
                // This group has backdrop quads and must be processed standalone
                // (not batched) because backdrop sub-passes interleave between
                // stratum content draws.
                // Only the first stratum (or the first stratum with content) uses
                // the original load_op (which may clear). Subsequent strata must
                // load to preserve content from earlier strata and backdrop
                // composites between them.
                let mut stratum_load_op = if surface_cleared {
                    wgpu::LoadOp::Load
                } else {
                    load_op
                };
                surface_cleared = true;

                for stratum in &gr.strata {
                    // Render this stratum's content into the target.
                    if stratum.count > 0 {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let mut render_pass =
                            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("Lumina Clipped Backdrop Stratum Pass"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: target,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: stratum_load_op,
                                        store: wgpu::StoreOp::Store,
                                    },
                                    depth_slice: None,
                                })],
                                depth_stencil_attachment: None,
                                timestamp_writes: None,
                                occlusion_query_set: None,
                                multiview_mask: None,
                            });

                        render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                        render_pass.set_bind_group(
                            1,
                            &resources.materials_gradients_bind_group,
                            &[],
                        );
                        render_pass.set_bind_group(
                            2,
                            resources.sdf_pipeline.frame_uniforms_bind_group(),
                            &[frame_uniforms_offset],
                        );
                        render_pass
                            .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                        render_pass.set_vertex_buffer(1, resources.background_buffer.slice());

                        crate::compositor::texture_batching::draw_textured_instances(
                            &mut render_pass,
                            &self.state.scaled_quad_buffer,
                            stratum.start,
                            stratum.count,
                            &resources.materials,
                            textures,
                            None,
                            resources.sdf_pipeline.dummy_texture_bind_group(),
                        );
                        drop(render_pass);
                        stratum_load_op = wgpu::LoadOp::Load;
                    }

                    // Run backdrop sub-pass for this stratum's regions.
                    if !stratum.backdrop_regions.is_empty() {
                        let clip_rect_phys = gr.clip_rect.map(|[x, y, w, h]| {
                            [
                                (x * scale) as u32,
                                (y * scale) as u32,
                                (w * scale).ceil() as u32,
                                (h * scale).ceil() as u32,
                            ]
                        });

                        let device_arc = self
                            .state
                            .stored_device
                            .clone()
                            .ok_or(CompositorError::NotInitialized)?;
                        let queue_arc = self
                            .state
                            .stored_queue
                            .clone()
                            .ok_or(CompositorError::NotInitialized)?;
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        let (source_w, source_h) = self.state.physical_size;

                        let source_view = resources
                            .clipped_scene_target
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?
                            .view
                            .clone();

                        crate::compositor::render::backdrop_subpass::run_backdrop_sub_pass(
                            resources,
                            &device_arc,
                            &queue_arc,
                            encoder,
                            &stratum.backdrop_regions,
                            &stratum.region_indices,
                            &source_view,
                            (source_w, source_h),
                            crate::compositor::render::backdrop_subpass::BackdropCompositeTarget::Scene {
                                view: target,
                                physical_dims: (width, height),
                                clip_rect: clip_rect_phys,
                                stencil_test: None,
                            },
                            time,
                            scale,
                        )?;
                    }
                }

                gi += 1;
            } else if !gr.has_stencil && !gr.has_alpha_mask {
                // --- Non-stencil group: batch consecutive non-stencil groups into one pass ---
                let run_start = gi;
                gi += 1;
                // Advance past groups until we hit a group that owns its own
                // arm: stencil, alpha-mask, backdrop, filter, or isolation.
                // Batching one of those in would draw it straight into the
                // scene, silently discarding the very thing that makes it
                // special — for an isolated layer, its weight and its sum.
                while gi < group_ranges.len() {
                    let next = &group_ranges[gi];
                    if filter(next)
                        && (next.has_stencil
                            || next.has_alpha_mask
                            || next.has_backdrop()
                            || next.filter.is_some()
                            || next.isolated_layer.is_some())
                    {
                        break;
                    }
                    gi += 1;
                }

                // Check if any group in this run has content to render
                let has_content = group_ranges[run_start..gi]
                    .iter()
                    .any(|g| filter(g) && !g.has_stencil && !g.has_alpha_mask);
                if !has_content {
                    continue;
                }

                let pass_load_op = if surface_cleared {
                    wgpu::LoadOp::Load
                } else {
                    load_op
                };
                surface_cleared = true;

                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;

                #[cfg(feature = "gpu-profiler")]
                let query = self
                    .gpu_timestamps
                    .as_ref()
                    .map(|ts| ts.begin_pass_query("clipped_quad_batch", encoder));
                #[cfg(feature = "gpu-profiler")]
                let timestamp_writes = query
                    .as_ref()
                    .and_then(|q| q.render_pass_timestamp_writes());

                let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Clipped Quad Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: pass_load_op,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: {
                        #[cfg(feature = "gpu-profiler")]
                        {
                            timestamp_writes
                        }
                        #[cfg(not(feature = "gpu-profiler"))]
                        {
                            None
                        }
                    },
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                for batch_gr in &group_ranges[run_start..gi] {
                    if !filter(batch_gr)
                        || batch_gr.has_stencil
                        || batch_gr.has_alpha_mask
                        || batch_gr.filter.is_some()
                    {
                        continue;
                    }

                    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    render_pass.set_bind_group(
                        2,
                        resources.sdf_pipeline.frame_uniforms_bind_group(),
                        &[frame_uniforms_offset],
                    );
                    render_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    render_pass.set_vertex_buffer(1, resources.background_buffer.slice());

                    crate::compositor::texture_batching::draw_textured_instances(
                        &mut render_pass,
                        &self.state.scaled_quad_buffer,
                        batch_gr.content_start(),
                        batch_gr.content_count(),
                        &resources.materials,
                        textures,
                        None,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                    );
                }
                drop(render_pass);

                #[cfg(feature = "gpu-profiler")]
                if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
                    ts.end_query(encoder, query);
                }
            } else {
                // Stencil group with needs_stencil=false or stencil_count=0: skip
                gi += 1;
            }
        }

        // If the surface was never touched and load_op was Clear, emit a clear pass
        if !surface_cleared {
            let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Lumina Surface Clear"),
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
                multiview_mask: None,
            });
        }

        Ok(())
    }

    /// No-`text` counterpart to the method below: nothing ever accumulates
    /// into a [`ClippedTextPlan`] without the feature, so every phase's group
    /// lists are empty and there is nothing to draw. Keeping the call valid
    /// preserves the interleaved phase structure of `render_clipped_quads`
    /// without a cfg island at each of its call sites.
    #[cfg(not(feature = "text"))]
    #[allow(clippy::too_many_arguments)]
    fn draw_clipped_text_phase(
        &mut self,
        _device: &wgpu::Device,
        _encoder: &mut wgpu::CommandEncoder,
        _target: &wgpu::TextureView,
        _plain_groups: &[(Option<[f32; 4]>, u32, u32)],
        _styled_groups: &[(Option<[f32; 4]>, u32, u32)],
        _sdf_groups: &[(Option<[f32; 4]>, u32, u32)],
        _vibrant_groups: &[(u32, u32, crate::api::text_content::VibrantTextConfig)],
        _width: u32,
        _height: u32,
    ) -> Result<(), CompositorError> {
        Ok(())
    }

    /// Draws pre-accumulated text instances for one phase of clipped rendering.
    ///
    /// Text instances must already be in the GPU buffer (uploaded once for all phases).
    /// Each phase's clip groups define scissor rects and instance ranges to draw.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    fn draw_clipped_text_phase(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        plain_groups: &[(Option<[f32; 4]>, u32, u32)],
        styled_groups: &[(Option<[f32; 4]>, u32, u32)],
        sdf_groups: &[(Option<[f32; 4]>, u32, u32)],
        vibrant_groups: &[(u32, u32, crate::api::text_content::VibrantTextConfig)],
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        #[cfg(not(feature = "text-sdf"))]
        let _ = sdf_groups; // scalable text fell back to the raster lanes
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let buffer_capacity = self.state.text_buffer_capacity;

        // Draw plain text groups
        if !plain_groups.is_empty() {
            let text_pipeline = resources
                .text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let glyph_atlas = resources
                .glyph_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let text_instance_buffer = resources
                .text_instance_buffer
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;

            let text_uniforms = crate::TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
                .with_blend_space(crate::backend::BlendSpace::of_format(
                    resources.sdf_pipeline.surface_format(),
                ));
            let text_uniforms_offset = text_pipeline.write_uniforms(&queue, &text_uniforms);

            let atlas_bind_group_key =
                text_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
            if let Some(atlas_bind_group) =
                text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
            {
                #[cfg(feature = "gpu-profiler")]
                let query = self
                    .gpu_timestamps
                    .as_ref()
                    .map(|ts| ts.begin_pass_query("clipped_text", encoder));
                #[cfg(feature = "gpu-profiler")]
                let timestamp_writes = query
                    .as_ref()
                    .and_then(|q| q.render_pass_timestamp_writes());

                let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Clipped Text Phase"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: {
                        #[cfg(feature = "gpu-profiler")]
                        {
                            timestamp_writes
                        }
                        #[cfg(not(feature = "gpu-profiler"))]
                        {
                            None
                        }
                    },
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                render_pass.set_pipeline(text_pipeline.pipeline());
                render_pass.set_bind_group(
                    0,
                    text_pipeline.uniform_bind_group(),
                    &[text_uniforms_offset],
                );
                render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
                render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, text_instance_buffer.slice(..));

                for &(_clip_bounds, start, count) in plain_groups {
                    let clamped_start = start.min(buffer_capacity as u32);
                    let clamped_count = count.min(buffer_capacity as u32 - clamped_start);
                    if clamped_count == 0 {
                        continue;
                    }

                    render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
                }
                drop(render_pass);

                #[cfg(feature = "gpu-profiler")]
                if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
                    ts.end_query(encoder, query);
                }
            }
        }

        // Draw styled text groups
        if !styled_groups.is_empty() {
            let styled_pipeline = resources
                .styled_text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let glyph_atlas = resources
                .glyph_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let styled_instance_buffer = resources
                .styled_text_instance_buffer
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;

            let text_uniforms = crate::TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
                .with_blend_space(crate::backend::BlendSpace::of_format(
                    resources.sdf_pipeline.surface_format(),
                ));
            let text_uniforms_offset = styled_pipeline.write_uniforms(&queue, &text_uniforms);

            let atlas_bind_group_key =
                styled_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
            if let Some(atlas_bind_group) =
                styled_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
            {
                #[cfg(feature = "gpu-profiler")]
                let query = self
                    .gpu_timestamps
                    .as_ref()
                    .map(|ts| ts.begin_pass_query("clipped_styled_text", encoder));
                #[cfg(feature = "gpu-profiler")]
                let timestamp_writes = query
                    .as_ref()
                    .and_then(|q| q.render_pass_timestamp_writes());

                let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Clipped Styled Text Phase"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: {
                        #[cfg(feature = "gpu-profiler")]
                        {
                            timestamp_writes
                        }
                        #[cfg(not(feature = "gpu-profiler"))]
                        {
                            None
                        }
                    },
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                render_pass.set_pipeline(styled_pipeline.pipeline());
                render_pass.set_bind_group(
                    0,
                    styled_pipeline.uniform_bind_group(),
                    &[text_uniforms_offset],
                );
                render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
                render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, styled_instance_buffer.slice(..));

                for &(_clip_bounds, start, count) in styled_groups {
                    let clamped_start = start.min(buffer_capacity as u32);
                    let clamped_count = count.min(buffer_capacity as u32 - clamped_start);
                    if clamped_count == 0 {
                        continue;
                    }

                    render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
                }
                drop(render_pass);

                #[cfg(feature = "gpu-profiler")]
                if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
                    ts.end_query(encoder, query);
                }
            }
        }

        // Draw SDF (scalable) text groups
        #[cfg(feature = "text-sdf")]
        if !sdf_groups.is_empty() {
            let sdf_text_pipeline = resources
                .sdf_text_pipeline
                .as_ref()
                .ok_or(CompositorError::TextPipelineNotInitialized)?;
            let sdf_atlas = resources
                .sdf_atlas
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;
            let sdf_instance_buffer = resources
                .sdf_text_instance_buffer
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;

            let sdf_uniforms = crate::backend::pipelines::SdfTextUniforms::new(
                [width as f32, height as f32],
                [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
                4.0, // SDF range - should match generator config
            )
            .with_blend_space(crate::backend::BlendSpace::of_format(
                resources.sdf_pipeline.surface_format(),
            ));
            let sdf_uniforms_offset = sdf_text_pipeline.write_uniforms(&queue, &sdf_uniforms);

            let atlas_bind_group_key =
                sdf_text_pipeline.ensure_atlas_bind_group_cached(device, sdf_atlas.texture_view());
            if let Some(atlas_bind_group) =
                sdf_text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
            {
                let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Clipped SDF Text Phase"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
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
                    multiview_mask: None,
                });

                render_pass.set_pipeline(sdf_text_pipeline.pipeline());
                render_pass.set_bind_group(
                    0,
                    sdf_text_pipeline.uniform_bind_group(),
                    &[sdf_uniforms_offset],
                );
                render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
                render_pass.set_vertex_buffer(0, sdf_text_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, sdf_instance_buffer.slice(..));

                for &(_clip_bounds, start, count) in sdf_groups {
                    let clamped_start = start.min(buffer_capacity as u32);
                    let clamped_count = count.min(buffer_capacity as u32 - clamped_start);
                    if clamped_count == 0 {
                        continue;
                    }

                    render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
                }
            }
        }

        // Draw vibrant text groups
        for &(start, count, ref config) in vibrant_groups {
            if count == 0 {
                continue;
            }

            // Blit current output to scene texture so the vibrant shader can sample the backdrop
            self.blit_output_to_scene(device, &queue, encoder, target, width, height)?;

            // Render vibrant text instances
            self.render_vibrant_text_instance_range(
                device,
                encoder,
                target,
                start,
                count,
                config,
                false,
                width,
                height,
                [0.0, 0.0],
            )?;
        }

        self.finalize_frame_tracker();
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
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Lumina Overlay Encoder"),
        });

        #[cfg(feature = "gpu-profiler")]
        if let Some(ref mut timestamps) = self.gpu_timestamps {
            timestamps.begin_frame(&device, &queue);
        }

        self.render_to_view(&mut encoder, target, quads, clear_color, time, None)?;

        queue.submit(std::iter::once(encoder.finish()));

        #[cfg(feature = "gpu-profiler")]
        if let Some(ref mut timestamps) = self.gpu_timestamps {
            timestamps.after_submit();
        }

        Ok(())
    }

    // ==============================
    // High-level text API
    // ==============================

    /// Returns whether high-level text support is enabled.
    ///
    /// When enabled, you can use `compositor.text("Hello").at(x, y).queue()`
    /// and text will be automatically rendered in `render()`.
    ///
    /// Text support is enabled by calling [`CompositorBuilder::with_text()`].
    /// Returns `false` if the `text` feature is not enabled.
    pub fn has_text_support(&self) -> bool {
        self.resources
            .as_ref()
            .is_some_and(|r| r.has_text_support())
    }

    /// Queues text for rendering via the high-level text API.
    ///
    /// Returns a [`TextBuilder`] for configuring the text. Call `.queue()` to
    /// add the text to the render queue, which will be automatically rendered
    /// when [`render()`](Self::render) is called.
    ///
    /// # Requirements
    ///
    /// This requires high-level text support to be enabled via
    /// [`CompositorBuilder::with_text()`]. If not enabled, queued text
    /// is silently ignored.
    ///
    /// Requires the `text` feature.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::api::Color;
    ///
    /// compositor.text("Hello, World!")
    ///     .at(100.0, 50.0)
    ///     .size(24.0)
    ///     .color(Color::WHITE)
    ///     .queue();
    ///
    /// compositor.render(...)?;  // Queued text is automatically rendered
    /// ```
    ///
    /// [`TextBuilder`]: crate::compositor::TextBuilder
    #[cfg(feature = "text")]
    pub fn text(&mut self, content: &str) -> TextBuilder<'_> {
        TextBuilder::new(self, content.to_string())
    }

    /// Clears all queued text.
    ///
    /// This is called automatically after `render()`, but can be called
    /// manually if you want to discard queued text without rendering.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn clear_text_queue(&mut self) {
        self.state.queued_text.clear();
    }

    /// Returns the number of text items currently queued.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn queued_text_count(&self) -> usize {
        self.state.queued_text.len()
    }

    /// Queues all text from a ViewTree's positioned text output.
    ///
    /// This bridges ViewTree's declarative text content to the compositor's
    /// rendering pipeline, allowing you to use ViewTree's layout-aware text
    /// positioning with compositor's text rendering.
    ///
    /// Text is rendered in the next `render()` call and automatically cleared.
    ///
    /// Requires the `text` feature.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let mut tree = ViewTree::new(root_view)?;
    /// tree.compute_layout_with_text(width, height, &mut text_measurer)?;
    ///
    /// let quads = tree.generate_quads();
    /// let positioned_text = tree.generate_positioned_text();
    ///
    /// compositor.queue_positioned_text(&positioned_text);
    /// compositor.render(&device, &queue, RenderRequest {
    ///     quads: &quads,
    ///     ..
    /// })?;
    /// ```
    #[cfg(feature = "text")]
    pub fn queue_positioned_text(&mut self, text_items: Vec<PositionedText>) {
        use crate::compositor::state::QueuedText;
        use crate::text::TextStyle;

        for item in text_items {
            // Build TextStyle if shadow or outline is present
            let style = if item.shadow.is_some() || item.outline.is_some() {
                let mut ts = TextStyle::new().fill(item.color);

                if let Some(shadow) = &item.shadow {
                    let shadow_color = [
                        shadow.color.r,
                        shadow.color.g,
                        shadow.color.b,
                        shadow.color.a,
                    ];
                    if shadow.blur > 0.0 {
                        ts = ts.shadow_blur(shadow_color, shadow.offset, shadow.blur);
                    } else {
                        ts = ts.shadow(shadow_color, shadow.offset);
                    }
                }

                if let Some(outline) = &item.outline {
                    let outline_color = [
                        outline.color.r,
                        outline.color.g,
                        outline.color.b,
                        outline.color.a,
                    ];
                    ts = ts.outline(outline_color, outline.width);
                }

                Some(ts)
            } else {
                None
            };

            self.state.queued_text.push(QueuedText {
                content: item.text,
                position: [item.x, item.y],
                z_index: item.z_index,
                font_size: item.font_size,
                line_height: item.line_height,
                color: Color::linear(item.color[0], item.color[1], item.color[2], item.color[3]),
                max_width: Some(item.width),
                scalable: item.scalable,
                style,
                clip_bounds: item.clip_bounds,
                vibrant: item.vibrant,
                render_layer: item.render_layer,
                font_family: item.font_family,
                letter_spacing: item.letter_spacing,
                font_weight: item.font_weight,
                font_style: item.font_style,
                font_features: item.font_features,
                text_scale: item.text_scale,
                overflow: item.overflow,
                scroll_container_key: item.scroll_container_key,
                filter_layer: item.filter_layer,
                isolated_layer: item.isolated_layer,
                screen_layer: item.screen_layer,
                view_key: item.view_key,
                edit_info: item.edit_info,
            });
        }
    }

    /// Queues positioned text from a ViewTree with an offset applied.
    ///
    /// This is a convenience method for rendering sub-trees at specific positions.
    /// All positions in the input are offset by (offset_x, offset_y) before queuing.
    ///
    /// Requires the `text` feature.
    ///
    /// # Arguments
    /// * `text_items` - Positioned text items from [`ViewTree::generate_positioned_text`]
    /// * `offset_x` - X offset to apply to all positions
    /// * `offset_y` - Y offset to apply to all positions
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Render a sub-tree at position (100, 200)
    /// let sub_tree_text = sub_tree.generate_positioned_text();
    /// compositor.queue_positioned_text_offset(&sub_tree_text, 100.0, 200.0);
    /// ```
    #[cfg(feature = "text")]
    pub fn queue_positioned_text_offset(
        &mut self,
        text_items: Vec<PositionedText>,
        offset_x: f32,
        offset_y: f32,
    ) {
        let offset_items: Vec<_> = text_items
            .into_iter()
            .map(|item| item.offset(offset_x, offset_y))
            .collect();
        self.queue_positioned_text(offset_items);
    }

    /// Loads a font from raw bytes (TTF/OTF/TTC/WOFF/WOFF2).
    ///
    /// The font becomes available immediately for all subsequent text
    /// rendering — both by family name and as a shaping fallback when the
    /// primary family lacks glyphs for certain characters. Text already
    /// queued or rendered picks up the new coverage on the next frame: all
    /// shaped-text caches and rendered-pixel caches holding pre-load output
    /// are invalidated here.
    ///
    /// Returns `Ok(true)` if the font was loaded, `Ok(false)` if fontdb
    /// rejected the data (malformed or unsupported format), and
    /// `Err(CompositorError::TextNotEnabled)` when built without
    /// `CompositorBuilder::with_text()`.
    ///
    /// Trigger a redraw after loading; the compositor does not render on its
    /// own.
    ///
    /// # Example
    /// ```ignore
    /// compositor.load_font(include_bytes!("fonts/NotoSansJP-Regular.ttf"))?;
    /// ```
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn load_font(&mut self, data: &[u8]) -> Result<bool, CompositorError> {
        self.load_fonts(&[data]).map(|loaded| loaded > 0)
    }

    /// Loads multiple fonts at once. Returns how many were accepted.
    ///
    /// Equivalent to calling [`load_font`](Self::load_font) per font, but
    /// the rendered-pixel caches are dropped once at the end rather than
    /// per font.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn load_fonts(&mut self, fonts: &[&[u8]]) -> Result<usize, CompositorError> {
        let text_renderer = self
            .text_renderer_mut()
            .ok_or(CompositorError::TextNotEnabled)?;
        let loaded = fonts
            .iter()
            .filter(|data| text_renderer.load_font_data(data.to_vec()))
            .count();
        if loaded > 0 {
            // The TextRenderer invalidated shaped state (buffer cache, font
            // generation). Rendered-pixel caches still hold frames drawn with
            // the old coverage — tofu, or fallback glyphs the new font now
            // overrides — so drop them the same way resize() does.
            self.drop_rendered_pixel_caches();
        }
        Ok(loaded)
    }

    /// Sets the OpenType features every run in `family` is shaped with
    /// unless the run sets the same tag itself.
    ///
    /// See [`TextRenderer::set_family_default_features`] for the contract.
    /// On top of it, this drops the rendered-pixel caches, since frames
    /// drawn before the change hold the old glyph selection.
    ///
    /// Requires the `text` feature.
    ///
    /// [`TextRenderer::set_family_default_features`]: crate::text::TextRenderer::set_family_default_features
    #[cfg(feature = "text")]
    pub fn set_family_default_features(
        &mut self,
        family: impl Into<String>,
        features: crate::api::FontFeatures,
    ) -> Result<(), CompositorError> {
        self.text_renderer_mut()
            .ok_or(CompositorError::TextNotEnabled)?
            .set_family_default_features(family, features);
        self.drop_rendered_pixel_caches();
        Ok(())
    }

    /// Drops every cache holding rendered pixels, the way `resize()` does,
    /// after a change that alters how already-drawn text shapes.
    #[cfg(feature = "text")]
    fn drop_rendered_pixel_caches(&mut self) {
        self.state.blur_cache.clear();
        self.content_layer_cache.clear();
        self.layer_filter_cache.clear();
    }

    /// Returns a mutable reference to the internal TextRenderer.
    ///
    /// This is only available when high-level text support is enabled.
    /// Use this for advanced text operations like loading custom fonts —
    /// though prefer [`load_font`](Self::load_font), which also invalidates
    /// shaped-text and rendered-pixel caches.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn text_renderer_mut(&mut self) -> Option<&mut crate::text::TextRenderer> {
        self.resources
            .as_mut()
            .and_then(|r| r.text_renderer.as_mut())
    }

    /// Returns an immutable reference to the internal TextRenderer.
    ///
    /// Use this for read-only operations like hit-testing and measuring.
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn text_renderer(&self) -> Option<&crate::text::TextRenderer> {
        self.resources
            .as_ref()
            .and_then(|r| r.text_renderer.as_ref())
    }

    /// Returns a mutable reference to the internal GlyphAtlas.
    ///
    /// This is only available when high-level text support is enabled.
    /// Use this for advanced operations like checking atlas usage or clearing the cache.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn glyph_atlas_mut(&mut self) -> Option<&mut crate::text::GlyphAtlas> {
        self.resources.as_mut().and_then(|r| r.glyph_atlas.as_mut())
    }

    /// Returns mutable references to both the TextRenderer and GlyphAtlas.
    ///
    /// This is useful when you need to call methods like `prepare_buffer`
    /// that require both resources simultaneously.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn text_resources_mut(
        &mut self,
    ) -> Option<(&mut crate::text::TextRenderer, &mut crate::text::GlyphAtlas)> {
        self.resources.as_mut().and_then(|r| {
            match (r.text_renderer.as_mut(), r.glyph_atlas.as_mut()) {
                (Some(tr), Some(ga)) => Some((tr, ga)),
                _ => None,
            }
        })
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
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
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
        let _span =
            tracing::trace_span!("Compositor::render_text", instances = instances.len()).entered();
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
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
        let uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());
        let text_uniforms_offset = text_pipeline.write_uniforms(queue, &uniforms);

        // Scale and upload instance data using reusable buffer
        let count = self
            .state
            .scale_and_upload_text(queue, instance_buffer, instances);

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
            multiview_mask: None,
        });

        // Apply damage-aware scissor rect if provided
        if let Some(dmg) = damage {
            let physical_damage = dmg.to_physical(scale);
            if !physical_damage.is_full_viewport(width, height) {
                let (x, y, w, h) = physical_damage.as_scissor_rect();
                if let Some((cx, cy, cw, ch)) = super::clamp_scissor_rect(x, y, w, h, width, height)
                {
                    render_pass.set_scissor_rect(cx, cy, cw, ch);
                }
            }
        }

        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(
            0,
            text_pipeline.uniform_bind_group(),
            &[text_uniforms_offset],
        );
        // Borrow cache for reading during render pass
        let Some(atlas_bind_group) = text_pipeline.get_cached_atlas_bind_group(cache_key) else {
            return Ok(());
        };
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..count as u32);

        Ok(())
    }

    /// Renders additional text instances using internal resources.
    ///
    /// This is a convenience method for rendering pre-prepared text instances
    /// (e.g., from IME preedit buffers) without needing direct access to the
    /// internal glyph atlas and instance buffer.
    ///
    /// Requires the `text` feature and high-level text support enabled via
    /// [`CompositorBuilder::with_text()`].
    #[cfg(feature = "text")]
    pub fn render_extra_text(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        instances: &[TextInstance],
    ) -> Result<(), CompositorError> {
        if instances.is_empty() {
            return Ok(());
        }

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let text_pipeline = resources
            .text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let instance_buffer = resources
            .text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let width = self.state.width();
        let height = self.state.height();

        // Update text uniforms
        let uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());
        let text_uniforms_offset = text_pipeline.write_uniforms(queue, &uniforms);

        // Scale and upload instance data
        let count = self
            .state
            .scale_and_upload_text(queue, instance_buffer, instances);
        if count == 0 {
            return Ok(());
        }

        // Ensure atlas bind group is cached
        let cache_key =
            text_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());

        // Render pass
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Extra Text Render Pass"),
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
            multiview_mask: None,
        });

        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(
            0,
            text_pipeline.uniform_bind_group(),
            &[text_uniforms_offset],
        );
        let Some(atlas_bind_group) = text_pipeline.get_cached_atlas_bind_group(cache_key) else {
            return Ok(());
        };
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..count as u32);

        Ok(())
    }

    /// Clears text pipeline bind group caches.
    ///
    /// Call this after glyph atlas growth to invalidate stale bind groups
    /// that reference the old (pre-growth) texture. Only clears caches for
    /// pipelines that bind the glyph or SDF atlas texture.
    #[cfg(feature = "text")]
    pub(crate) fn clear_text_bind_group_caches(resources: &CompositorResources) {
        if let Some(ref text) = resources.text_pipeline {
            text.clear_bind_group_cache();
        }
        if let Some(ref styled) = resources.styled_text_pipeline {
            styled.clear_bind_group_cache();
        }
        if let Some(ref vibrant) = resources.vibrant_text_pipeline {
            vibrant.clear_bind_group_cache();
        }
        #[cfg(feature = "text-sdf")]
        if let Some(ref sdf) = resources.sdf_text_pipeline {
            sdf.clear_bind_group_cache();
        }
    }

    /// Grows text instance buffers if overflow was detected last frame.
    ///
    /// Mirrors [`GlyphAtlas::grow_if_needed`] — doubles capacity, or jumps
    /// straight to what the overflowing frame asked for when that is more than
    /// double (a screen transition renders both screens over the live tree, so
    /// the glyph count can triple between two frames, and one doubling per
    /// frame would drop text on each frame it takes to catch up). Capped at
    /// max, and recreates all text instance GPU buffers. No GPU copy is needed
    /// because text buffers are rewritten fresh each frame (unlike the glyph
    /// atlas which preserves cached texture data).
    ///
    /// Called from the begin-frame section of each render entry point,
    /// alongside atlas growth.
    #[cfg(feature = "text")]
    pub(crate) fn grow_text_buffers_if_needed(
        state: &mut CompositorState,
        resources: &mut CompositorResources,
        device: &wgpu::Device,
    ) {
        if !state.text_buffer_needs_growth {
            return;
        }
        state.text_buffer_needs_growth = false;

        let old_capacity = state.text_buffer_capacity;
        let target = std::mem::take(&mut state.text_buffer_growth_target);
        let new_capacity = (old_capacity * 2)
            .max(target)
            .min(state.max_text_buffer_capacity);
        if new_capacity == old_capacity {
            // Already at max — nothing to grow
            return;
        }

        tracing::info!(
            old_capacity,
            new_capacity,
            max = state.max_text_buffer_capacity,
            "Growing text instance buffers"
        );

        // Recreate plain text buffer
        if resources.text_instance_buffer.is_some() {
            resources.text_instance_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Lumina Text Instance Buffer"),
                size: (new_capacity * std::mem::size_of::<TextInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }

        // Recreate styled text buffer
        if resources.styled_text_instance_buffer.is_some() {
            resources.styled_text_instance_buffer =
                Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina Styled Text Instance Buffer"),
                    size: (new_capacity * std::mem::size_of::<StyledTextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }

        // Recreate vibrant text buffer
        if resources.vibrant_text_instance_buffer.is_some() {
            resources.vibrant_text_instance_buffer =
                Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina Vibrant Text Instance Buffer"),
                    size: (new_capacity * std::mem::size_of::<TextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }

        // Recreate RTT text buffer
        if resources.rtt_text_instance_buffer.is_some() {
            resources.rtt_text_instance_buffer =
                Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina RTT Text Instance Buffer"),
                    size: (new_capacity * std::mem::size_of::<TextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }

        // Recreate SDF text buffer
        #[cfg(feature = "text-sdf")]
        if resources.sdf_text_instance_buffer.is_some() {
            resources.sdf_text_instance_buffer =
                Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina SDF Text Instance Buffer"),
                    size: (new_capacity * std::mem::size_of::<SdfTextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }

        // Recreate RTT SDF text buffer
        #[cfg(feature = "text-sdf")]
        if resources.rtt_sdf_text_instance_buffer.is_some() {
            resources.rtt_sdf_text_instance_buffer =
                Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Lumina RTT SDF Text Instance Buffer"),
                    size: (new_capacity * std::mem::size_of::<SdfTextInstance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }

        state.text_buffer_capacity = new_capacity;
    }

    /// Clears all pipeline bind group caches.
    ///
    /// Call this when render targets are resized or recreated to avoid
    /// holding references to stale texture views.
    pub fn clear_bind_group_caches(&mut self) {
        if let Some(ref mut resources) = self.resources {
            // Kawase and DualFilter no longer hold pointer-keyed bind-group
            // caches — their isolated encode paths build fresh bind groups per
            // pass — so there is nothing to clear here for them.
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

    // ==========================================================================
    // Render-to-Texture API
    // ==========================================================================

    /// Begins the per-frame lifecycle of the shared registries and cursors
    /// (materials, styles, instance-buffer append cursors, uniform slots) —
    /// exactly once per frame.
    ///
    /// Buffer writes are immediate while render passes are deferred, so an
    /// RTT prep pass (fade flattening) that records draws referencing
    /// material/style slots and uniform offsets must not have those slots
    /// re-assigned by the terminal render call's own registration. The first
    /// registering call of the frame — `prepare_fade_composites` or
    /// `render_clipped_quads` itself — performs the reset; the terminal call
    /// then closes the frame by clearing the flag.
    ///
    /// Clearing styles each frame also keeps the dedup map from growing
    /// unbounded: without it, each new `InstanceStyle` (e.g. when material
    /// IDs shift between frames) would append forever.
    fn prepare_frame_resources(&mut self) {
        if self.state.frame_resources_prepared {
            return;
        }
        self.state.frame_resources_prepared = true;
        if let Some(resources) = self.resources.as_mut() {
            resources.materials.clear();
            resources.styles.clear();
            resources.begin_frame();
        }
    }

    /// Starts the frame's style epoch for the direct render entry points
    /// (`render`, `render_with_auto_backdrop`, `render_instances`,
    /// `render_to_view`): clears the style dedup table once per frame so
    /// per-frame-unique appearances (animated colors) cannot accumulate
    /// across frames — unbounded growth re-uploads the whole table every
    /// frame and eventually exceeds wgpu's 128 MiB buffer-binding limit.
    ///
    /// Guarded by the same `frame_resources_prepared` flag as
    /// [`prepare_frame_resources`](Self::prepare_frame_resources), because
    /// the epoch must span *all* of a frame's calls: an RTT prep pass
    /// (`render_quads_and_text_to_texture`) records deferred passes whose
    /// style ids must still be valid when a later terminal call syncs the
    /// style buffer into the same submission. Style ids are append-stable
    /// within an epoch, so only the first call of the frame may clear.
    /// Every entry point then resets the flag immediately after preparing,
    /// mirroring `render_clipped_quads` — safe because prep passes begin
    /// the epoch themselves before the entry point runs, and every in-tree
    /// `render_to_view` caller submits its encoder before the next entry.
    ///
    /// Unlike the clipped path this deliberately leaves `materials` alone:
    /// the direct entry points document that pre-registered material ids
    /// stay valid across frames.
    pub(crate) fn prepare_frame_styles(&mut self) {
        if self.state.frame_resources_prepared {
            return;
        }
        self.state.frame_resources_prepared = true;
        if let Some(resources) = self.resources.as_mut() {
            resources.styles.clear();
        }
    }

    /// Renders each [`FadeLayer`](crate::layout::FadeLayer) to a pooled
    /// texture, returning the composites for `render_clipped_quads` to blit
    /// with group opacity.
    ///
    /// When the target pool is exhausted (past `max_active`), a layer falls
    /// back to per-quad premultiply: its content is folded back into `groups`
    /// and the queued text — the same output the opacity cascade would have
    /// produced — so mass simultaneous fades degrade to the cheap
    /// approximation instead of dropping frames.
    pub fn prepare_fade_composites(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        layers: Vec<(crate::layout::FadeLayer, Option<usize>)>,
        groups: &mut Vec<crate::layout::ClippedQuadGroup>,
        textures: Option<&crate::backend::textures::TextureManager>,
    ) -> Vec<FadeComposite> {
        // First registering call of the frame: the RTT passes recorded below
        // reference style/material slots and uniform offsets that must
        // survive the terminal render call.
        self.prepare_frame_resources();
        let mut composites = Vec::new();
        for (layer, overlay_index) in layers {
            if layer.opacity <= 0.001 {
                continue; // invisible this frame; nothing to draw
            }
            match self.render_quads_and_text_to_texture(
                device,
                queue,
                encoder,
                &layer.quads,
                &layer.text,
                layer.bounds,
                textures,
            ) {
                Ok(target_index) => composites.push(FadeComposite {
                    target_index,
                    dest_rect: [
                        layer.bounds.x,
                        layer.bounds.y,
                        layer.bounds.width,
                        layer.bounds.height,
                    ],
                    opacity: layer.opacity,
                    content_size: [layer.bounds.width, layer.bounds.height],
                    z: layer.z,
                    overlay_index,
                }),
                Err(_) => {
                    // No target available: premultiply the content back into
                    // the scene (acquire already logged the pool exhaustion).
                    let premultiply = crate::layout::LayerTransform {
                        scale: [1.0, 1.0],
                        anchor: [0.0, 0.0],
                        offset: [0.0, 0.0],
                        opacity: layer.opacity,
                        z_offset: 0.0,
                    };
                    let mut quads = layer.quads;
                    for quad in &mut quads {
                        premultiply.apply_quad(quad);
                    }
                    groups.push(crate::layout::ClippedQuadGroup {
                        clip_rect: None,
                        clip_shapes: Vec::new(),
                        alpha_mask: None,
                        // Fade-layer fallback content never carries a filter tag:
                        // capture_fade_subtree refuses to flatten filtered quads,
                        // so they stay inline with their own filtered group.
                        filter: None,
                        quads,
                        overlay_index,
                        screen_layer: None,
                        shared_element: false,
                        isolated_layer: None,
                        scroll_container_key: None,
                    });
                    #[cfg(feature = "text")]
                    {
                        let mut text = layer.text;
                        for item in &mut text {
                            premultiply.apply_text(item);
                        }
                        self.queue_positioned_text(text);
                    }
                    #[cfg(not(feature = "text"))]
                    crate::compositor::note_dropped_text(layer.text.len());
                }
            }
        }
        composites
    }

    /// Blits the fade composites belonging to `slot` into the scene, ordered
    /// by their content z so overlapping fading siblings stack correctly.
    fn draw_fade_composites(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        composites: &[FadeComposite],
        slot: Option<usize>,
        scale: f32,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        let mut slot_composites: Vec<&FadeComposite> = composites
            .iter()
            .filter(|c| c.overlay_index == slot)
            .collect();
        if slot_composites.is_empty() {
            return Ok(());
        }
        slot_composites.sort_by(|a, b| a.z.partial_cmp(&b.z).unwrap_or(std::cmp::Ordering::Equal));
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        for composite in slot_composites {
            let rtt = resources.view_tree_targets.get(composite.target_index);
            let source_rect = [
                0.0,
                0.0,
                composite.content_size[0] / rtt.width as f32,
                composite.content_size[1] / rtt.height as f32,
            ];
            resources.blit_pipeline.encode_positioned(
                encoder,
                device,
                &crate::backend::pipelines::BlitPositionedParams {
                    // RTT over a transparent clear holds premultiplied alpha.
                    source_premultiplied: true,
                    source: &rtt.view,
                    target,
                    source_rect,
                    dest_rect: [
                        composite.dest_rect[0] * scale,
                        composite.dest_rect[1] * scale,
                        composite.dest_rect[2] * scale,
                        composite.dest_rect[3] * scale,
                    ],
                    viewport_size: [width as f32, height as f32],
                    opacity: composite.opacity,
                    corner_radii: [0.0; 4],
                    clear: false,
                },
            );
        }
        Ok(())
    }

    /// Renders quads and text directly to an offscreen texture.
    ///
    /// Takes pre-generated quads and text (in untransformed coordinates) and
    /// renders them to a pooled offscreen target, returning its index for
    /// later compositing via [`SortedRenderData::insert_texture_quad`]. Used
    /// for ViewTrees with a non-identity `RenderTransform` (scale != 1.0 or
    /// opacity < 1.0), which are rendered at 100% scale here and composited
    /// with the transform applied — avoiding font-atlas churn during scale
    /// animations.
    ///
    /// # Arguments
    /// * `device` - GPU device for resource creation
    /// * `queue` - GPU queue for buffer uploads
    /// * `encoder` - Command encoder for render commands
    /// * `quads` - Quads to render (in untransformed coordinates)
    /// * `text` - Positioned text to render (in untransformed coordinates)
    /// * `bounds` - Bounds of the content for target sizing
    ///
    /// # Returns
    /// Target index for use in TextureQuad compositing, or error if pool exhausted.
    pub fn render_quads_and_text_to_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        quads: &[crate::api::Quad],
        text: &[crate::layout::PositionedText],
        bounds: crate::layout::Rect,
        textures: Option<&crate::backend::textures::TextureManager>,
    ) -> Result<usize, CompositorError> {
        #[cfg(feature = "text")]
        use crate::backend::buffers::RenderLayer;
        use crate::backend::pipelines::SdfFrameUniforms;
        #[cfg(feature = "text")]
        use crate::compositor::state::QueuedText;
        use crate::compositor::state::SortedRenderData;

        // Calculate size from bounds
        let (width, height) = (bounds.width.ceil() as u32, bounds.height.ceil() as u32);
        let width = width.max(1);
        let height = height.max(1);

        // This pass populates the style table; make sure the frame's style
        // epoch has begun so the ids recorded here stay valid until the
        // terminal render call syncs and submits. No-op when a fade prep or
        // earlier RTT pass already began the epoch.
        self.prepare_frame_styles();

        // Acquire target from pool
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        let target_index = resources
            .view_tree_targets
            .acquire(device, width, height)
            .ok_or(CompositorError::ResourcePoolExhausted)?;

        // Convert Quad -> QuadInstance, translating to RTT texture coordinates.
        // The quads have positions in ViewTree's coordinate space (starting at bounds.x, bounds.y),
        // but the RTT texture viewport is (0, 0, width, height). We translate by -bounds.x/y.
        let offset_x = bounds.x;
        let offset_y = bounds.y;
        let quad_instances: Vec<_> = quads
            .iter()
            .map(|q| {
                let mut instance = q.to_instance(self);
                instance.position[0] -= offset_x;
                instance.position[1] -= offset_y;
                instance
            })
            .collect();

        // Convert PositionedText -> QueuedText with full TextStyle support
        // Also translate text positions to RTT texture coordinates
        #[cfg(feature = "text")]
        use crate::text::{TextStyle, TextTransform};
        #[cfg(feature = "text")]
        let queued_text: Vec<QueuedText> = text
            .iter()
            .map(|p| {
                let style = if p.shadow.is_some() || p.outline.is_some() {
                    Some(TextStyle {
                        fill: p.color,
                        shadow_color: p
                            .shadow
                            .as_ref()
                            .map(|s| s.color.into())
                            .unwrap_or_default(),
                        shadow_offset: p.shadow.as_ref().map(|s| s.offset).unwrap_or_default(),
                        shadow_blur: p.shadow.as_ref().map(|s| s.blur).unwrap_or_default(),
                        outline_color: p
                            .outline
                            .as_ref()
                            .map(|o| o.color.into())
                            .unwrap_or_default(),
                        outline_width: p.outline.as_ref().map(|o| o.width).unwrap_or_default(),
                        transform: TextTransform::default(),
                        letter_spacing: p.letter_spacing,
                    })
                } else {
                    None
                };
                // Translate text position and clip bounds to RTT texture coordinates
                let clip_bounds = p
                    .clip_bounds
                    .map(|[x, y, w, h]| [x - offset_x, y - offset_y, w, h]);
                QueuedText {
                    content: p.text.clone(),
                    position: [p.x - offset_x, p.y - offset_y],
                    z_index: p.z_index,
                    font_size: p.font_size,
                    line_height: p.line_height,
                    color: Color::from_linear_array(p.color),
                    max_width: Some(p.width),
                    scalable: p.scalable,
                    style,
                    clip_bounds,
                    vibrant: p.vibrant,
                    render_layer: RenderLayer::Background,
                    font_family: p.font_family.clone(),
                    letter_spacing: p.letter_spacing,
                    font_weight: p.font_weight,
                    font_style: p.font_style,
                    font_features: p.font_features.clone(),
                    text_scale: p.text_scale,
                    overflow: p.overflow,
                    scroll_container_key: None,
                    // Whole subtree renders into one RTT here; nested filter
                    // routing is not handled on this render-transform path (as
                    // with `scroll_container_key` above).
                    filter_layer: None,
                    isolated_layer: None,
                    screen_layer: None,
                    view_key: None,
                    edit_info: None,
                }
            })
            .collect();

        // Build sorted render data
        #[cfg(feature = "text")]
        let render_data = SortedRenderData::from_items(&quad_instances, queued_text);
        #[cfg(not(feature = "text"))]
        let render_data = {
            crate::compositor::note_dropped_text(text.len());
            SortedRenderData::from_quads(&quad_instances)
        };

        // Store queue reference for text rendering
        self.state.stored_queue = Some(Arc::new(queue.clone()));

        // Append quads to rtt_buffer via the style-indexed instancing path
        // (Phase 15). `scale_and_append_to_buffer` converts each QuadInstance
        // into the CompactInstance format the SDF pipeline's vertex layout
        // expects, populates the shared style buffer, and z-normalizes to
        // [0,1] to avoid GPU clipping. It appends at the buffer's per-frame
        // cursor — this function runs once per fade layer / transformed tree,
        // and its render passes execute at submit time, so a second call
        // writing at offset 0 would clobber the first pass's instances. Then
        // sync the material/gradient/polygon/style caches (the quads
        // registered materials via `to_instance`) so the bind group reflects
        // this RTT pass's data.
        let mut rtt_instance_base = 0u32;
        if !render_data.sorted_quads.is_empty() {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let (base, _count) = self.state.scale_and_append_to_buffer(
                device,
                queue,
                &mut resources.rtt_buffer,
                &mut resources.styles,
                &render_data.sorted_quads,
                Some(render_data.min_z),
                Some(render_data.max_z),
            );
            rtt_instance_base = base;

            let mat_sync = resources
                .materials
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            let grad_sync = resources
                .gradients
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            let poly_sync = resources
                .polygons
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            let style_sync = resources
                .styles
                .sync(device, queue)
                .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
            if mat_sync.needs_bind_group_rebuild()
                || grad_sync.needs_bind_group_rebuild()
                || poly_sync.needs_bind_group_rebuild()
                || style_sync.needs_bind_group_rebuild()
            {
                resources.materials_gradients_bind_group = resources
                    .sdf_pipeline
                    .create_materials_gradients_bind_group(
                        device,
                        resources.materials.gpu_buffer(),
                        resources.gradients.gpu_buffer(),
                        resources.polygons.gpu_buffer(),
                        resources.styles.gpu_buffer(),
                        resources.materials.shadow_gpu_buffer(),
                    );
            }
        }

        // Frame uniforms for the offscreen target size
        let frame_uniforms = SdfFrameUniforms::without_cursor([width as f32, height as f32], 0.0)
            .with_blend_space(self.blend_space())
            .with_debug_mode(self.state.debug_mode)
            .with_scale(self.state.scale_factor);
        let frame_uniforms_offset = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .write_frame_uniforms(queue, &frame_uniforms)
        };

        // Render batches to offscreen target
        use crate::compositor::state::RenderBatch;
        let mut is_first = true;
        for batch in &render_data.batches {
            match batch {
                RenderBatch::Quads { start, count } => {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let target_view = &resources.view_tree_targets.get(target_index).view;
                    let load_op = if is_first {
                        wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
                        })
                    } else {
                        wgpu::LoadOp::Load
                    };

                    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("RTT Quads Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target_view,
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
                        multiview_mask: None,
                    });

                    // Set viewport to content region - the texture may be larger (power-of-2)
                    // but we only render to the content area so NDC maps correctly
                    render_pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);

                    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    render_pass.set_bind_group(
                        2,
                        resources.sdf_pipeline.frame_uniforms_bind_group(),
                        &[frame_uniforms_offset],
                    );
                    render_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    render_pass.set_vertex_buffer(1, resources.rtt_buffer.slice());
                    // Batch ranges are relative to this call's upload; the
                    // pass's instances were appended at `rtt_instance_base`.
                    // Textured quads bind their texture like the main pass
                    // does, or a raster image flattens to its bare fill.
                    crate::compositor::texture_batching::draw_appended_textured_instances(
                        &mut render_pass,
                        &render_data.sorted_quads,
                        rtt_instance_base,
                        *start,
                        *count,
                        &resources.materials,
                        textures,
                        None,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                    );
                    is_first = false;
                }
                #[cfg(feature = "text")]
                RenderBatch::Text(texts) => {
                    // texts is already Vec<QueuedText>, pass directly
                    self.render_rtt_text_batch(
                        encoder,
                        target_index,
                        texts,
                        width,
                        height,
                        is_first,
                        render_data.max_z,
                    )?;
                    is_first = false;
                }
                #[cfg(feature = "text")]
                RenderBatch::VibrantText(_) => {
                    // Skip vibrant text in RTT
                }
                RenderBatch::TextureQuad { .. } | RenderBatch::ForeignTextureQuad { .. } => {
                    // Skip nested texture quads in RTT
                }
            }
        }

        Ok(target_index)
    }

    /// Helper to render a text batch to an RTT target, splitting the batch
    /// into its raster and SDF (scalable) lanes.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    fn render_rtt_text_batch(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_index: usize,
        texts: &[crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        is_first: bool,
        max_z: f32,
    ) -> Result<(), CompositorError> {
        if texts.is_empty() {
            return Ok(());
        }

        #[cfg(feature = "text-sdf")]
        {
            let sdf_ready = self
                .resources
                .as_ref()
                .is_some_and(|r| r.has_sdf_text_support());
            let (sdf_texts, raster_texts): (Vec<_>, Vec<_>) = texts
                .iter()
                .partition(|t| sdf_ready && t.scalable && t.style.is_none());
            self.render_rtt_raster_text_batch(
                encoder,
                target_index,
                &raster_texts,
                width,
                height,
                is_first,
                max_z,
            )?;
            // The first pass into a fresh RTT clears it; if the raster lane
            // had nothing to draw, that duty falls to the SDF lane.
            self.render_rtt_sdf_text_batch(
                encoder,
                target_index,
                &sdf_texts,
                width,
                height,
                is_first && raster_texts.is_empty(),
                max_z,
            )
        }
        #[cfg(not(feature = "text-sdf"))]
        {
            let all: Vec<&crate::compositor::state::QueuedText> = texts.iter().collect();
            self.render_rtt_raster_text_batch(
                encoder,
                target_index,
                &all,
                width,
                height,
                is_first,
                max_z,
            )
        }
    }

    /// Raster lane of [`render_rtt_text_batch`](Self::render_rtt_text_batch).
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    fn render_rtt_raster_text_batch(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_index: usize,
        texts: &[&crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        is_first: bool,
        max_z: f32,
    ) -> Result<(), CompositorError> {
        if texts.is_empty() {
            return Ok(());
        }

        let queue = self
            .state
            .stored_queue
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        // Prepare text instances using existing infrastructure
        let mut text_instances = Vec::new();
        for text in texts {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let text_renderer = resources
                .text_renderer
                .as_mut()
                .ok_or(CompositorError::TextNotEnabled)?;
            let glyph_atlas = resources
                .glyph_atlas
                .as_mut()
                .ok_or(CompositorError::TextNotEnabled)?;

            let buffer =
                crate::compositor::render::text_helpers::create_text_buffer(text_renderer, text);

            let instances = text_renderer.prepare_buffer_spaced(
                &buffer,
                glyph_atlas,
                queue,
                text.position,
                text.color.into(),
                text.letter_spacing,
            );

            // Apply subtree scale to glyph quads
            let ts = text.text_scale;
            let has_ts = (ts - 1.0).abs() >= 0.001;
            let origin = text.position;
            // Set z_index on instances (normalized to [0,1] range to avoid GPU clipping)
            text_instances.extend(instances.into_iter().map(|mut i| {
                if has_ts {
                    i = crate::compositor::render::text::scale_plain_glyph(&i, ts, origin);
                }
                i.z_index[0] = if max_z > 0.0 {
                    (text.z_index / max_z) * 0.999 + 0.0005
                } else {
                    0.5
                };
                i
            }));
        }

        if text_instances.is_empty() {
            return Ok(());
        }

        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let text_pipeline = resources
            .text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        // Use dedicated RTT text buffer to avoid overwriting during deferred render pass execution
        let rtt_text_instance_buffer = resources
            .rtt_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        // Append text instances after any earlier RTT text pass this frame
        // (one pass per fade layer / transformed tree — an offset-0 write here
        // would clobber the earlier pass's glyphs before the GPU reads them),
        // truncating to what fits and scheduling growth for next frame.
        let rtt_base = resources.rtt_text_append_cursor;
        let rtt_cap = self.state.text_buffer_capacity;
        let available = rtt_cap.saturating_sub(rtt_base);
        let rtt_count = if text_instances.len() > available {
            if rtt_cap < self.state.max_text_buffer_capacity {
                self.state.text_buffer_needs_growth = true;
                self.state.text_buffer_growth_target = self
                    .state
                    .text_buffer_growth_target
                    .max(rtt_base + text_instances.len());
                tracing::debug!(
                    needed = rtt_base + text_instances.len(),
                    capacity = rtt_cap,
                    buffer = "rtt",
                    "Text instance buffer overflow — growth scheduled for next frame"
                );
            }
            available
        } else {
            text_instances.len()
        };
        if rtt_count == 0 {
            return Ok(());
        }
        trace_text_upload(rtt_count as u32, "rtt-plain");
        queue.write_buffer(
            rtt_text_instance_buffer,
            (rtt_base * std::mem::size_of::<crate::backend::buffers::TextInstance>()) as u64,
            bytemuck::cast_slice(&text_instances[..rtt_count]),
        );

        // Viewport uniforms are per-pass (each fade layer renders at its own
        // content size) and render passes execute at submit time — this pass
        // writes its own dynamic-offset slot.
        let uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());
        let text_uniforms_offset = text_pipeline.write_uniforms(queue, &uniforms);

        // Ensure atlas bind group is ready
        let atlas_bind_group_key =
            text_pipeline.ensure_atlas_bind_group_cached(&device, glyph_atlas.texture_view());

        let load_op = if is_first {
            wgpu::LoadOp::Clear(wgpu::Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            })
        } else {
            wgpu::LoadOp::Load
        };

        // Get target view from resources
        let target_view = &resources.view_tree_targets.get(target_index).view;

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("RTT Text Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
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
            multiview_mask: None,
        });

        // Set viewport to content region - the texture may be larger (power-of-2)
        render_pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);

        render_pass.set_pipeline(text_pipeline.pipeline());
        // Per-pass uniform slot (each pass has its own viewport size)
        render_pass.set_bind_group(
            0,
            text_pipeline.uniform_bind_group(),
            &[text_uniforms_offset],
        );
        let Some(atlas_bind_group) =
            text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
        else {
            return Ok(());
        };
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, rtt_text_instance_buffer.slice(..));
        render_pass.draw(0..6, rtt_base as u32..(rtt_base + rtt_count) as u32);
        drop(render_pass);
        drop(atlas_bind_group); // Ref<'_> guard borrowing self.resources

        // Advance the per-frame cursor past this pass's instances.
        self.resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?
            .rtt_text_append_cursor = rtt_base + rtt_count;

        Ok(())
    }

    /// SDF (scalable) lane of [`render_rtt_text_batch`](Self::render_rtt_text_batch).
    ///
    /// Mirrors the raster lane: instances append at the dedicated RTT SDF
    /// buffer's per-frame cursor (an offset-0 write here would clobber an
    /// earlier fade layer's glyphs before the GPU reads them, and the shared
    /// SDF buffer belongs to the clipped path's single per-frame upload).
    #[cfg(feature = "text-sdf")]
    #[allow(clippy::too_many_arguments)]
    fn render_rtt_sdf_text_batch(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_index: usize,
        texts: &[&crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        is_first: bool,
        max_z: f32,
    ) -> Result<(), CompositorError> {
        use crate::backend::pipelines::SdfTextUniforms;

        if texts.is_empty() {
            return Ok(());
        }

        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        // Prepare SDF instances (fade RTTs render at logical resolution, so
        // no compositor scale is applied — matching the raster lane).
        let mut sdf_instances = Vec::new();
        for text in texts {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let text_renderer = resources
                .text_renderer
                .as_mut()
                .ok_or(CompositorError::TextNotEnabled)?;
            let sdf_atlas = resources
                .sdf_atlas
                .as_mut()
                .ok_or(CompositorError::TextNotEnabled)?;
            let sdf_generator = resources
                .sdf_generator
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;

            let buffer = crate::compositor::render::text_helpers::create_sdf_text_buffer(
                text_renderer,
                text,
            );
            let instances = text_renderer.prepare_buffer_sdf(
                &buffer,
                sdf_atlas,
                sdf_generator,
                &queue,
                text.position,
                text.color.into(),
                text.font_size,
            );

            // Clip bounds arrive already translated to RTT-local space, which
            // is also this target's pixel space (1x, offset zero).
            let phys_clip = match text.clip_bounds {
                Some([x, y, w, h]) => [x, y, w, h],
                None => [0.0, 0.0, 100_000.0, 100_000.0],
            };
            let ts = text.text_scale;
            let has_ts = (ts - 1.0).abs() >= 0.001;
            let origin = text.position;
            sdf_instances.extend(instances.into_iter().map(|mut i| {
                if has_ts {
                    i = crate::compositor::render::text::scale_sdf_glyph(&i, ts, origin);
                }
                i.z_index[0] = if max_z > 0.0 {
                    (text.z_index / max_z) * 0.999 + 0.0005
                } else {
                    0.5
                };
                i.clip_rect = phys_clip;
                i
            }));
        }

        if sdf_instances.is_empty() {
            return Ok(());
        }

        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let sdf_text_pipeline = resources
            .sdf_text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let sdf_atlas = resources
            .sdf_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let rtt_sdf_instance_buffer = resources
            .rtt_sdf_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        // Append after any earlier fade layer's SDF pass this frame,
        // truncating to what fits and scheduling growth for next frame.
        let rtt_base = resources.rtt_sdf_text_append_cursor;
        let rtt_cap = self.state.text_buffer_capacity;
        let available = rtt_cap.saturating_sub(rtt_base);
        let rtt_count = if sdf_instances.len() > available {
            if rtt_cap < self.state.max_text_buffer_capacity {
                self.state.text_buffer_needs_growth = true;
                self.state.text_buffer_growth_target = self
                    .state
                    .text_buffer_growth_target
                    .max(rtt_base + sdf_instances.len());
                tracing::debug!(
                    needed = rtt_base + sdf_instances.len(),
                    capacity = rtt_cap,
                    buffer = "rtt-sdf",
                    "Text instance buffer overflow — growth scheduled for next frame"
                );
            }
            available
        } else {
            sdf_instances.len()
        };
        if rtt_count == 0 {
            return Ok(());
        }
        trace_text_upload(rtt_count as u32, "rtt-sdf");
        queue.write_buffer(
            rtt_sdf_instance_buffer,
            (rtt_base * std::mem::size_of::<crate::backend::buffers::SdfTextInstance>()) as u64,
            bytemuck::cast_slice(&sdf_instances[..rtt_count]),
        );

        // Per-pass uniform slot (each fade layer renders at its own size).
        let sdf_uniforms = SdfTextUniforms::new(
            [width as f32, height as f32],
            [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
            4.0, // SDF range - should match generator config
        )
        .with_blend_space(crate::backend::BlendSpace::of_format(
            resources.sdf_pipeline.surface_format(),
        ));
        let sdf_uniforms_offset = sdf_text_pipeline.write_uniforms(&queue, &sdf_uniforms);

        let atlas_bind_group_key =
            sdf_text_pipeline.ensure_atlas_bind_group_cached(&device, sdf_atlas.texture_view());

        let load_op = if is_first {
            wgpu::LoadOp::Clear(wgpu::Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            })
        } else {
            wgpu::LoadOp::Load
        };

        let target_view = &resources.view_tree_targets.get(target_index).view;

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("RTT SDF Text Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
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
            multiview_mask: None,
        });
        render_pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
        render_pass.set_pipeline(sdf_text_pipeline.pipeline());
        render_pass.set_bind_group(
            0,
            sdf_text_pipeline.uniform_bind_group(),
            &[sdf_uniforms_offset],
        );
        let Some(atlas_bind_group) =
            sdf_text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
        else {
            return Ok(());
        };
        render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, sdf_text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, rtt_sdf_instance_buffer.slice(..));
        render_pass.draw(0..6, rtt_base as u32..(rtt_base + rtt_count) as u32);
        drop(render_pass);
        drop(atlas_bind_group); // Ref<'_> guard borrowing self.resources

        // Advance the per-frame cursor past this pass's instances.
        self.resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?
            .rtt_sdf_text_append_cursor = rtt_base + rtt_count;

        Ok(())
    }

    /// Sets the maximum number of concurrent ViewTree render targets.
    ///
    /// The default is 4, which is sufficient for most UIs with modals and
    /// overlays. Increase this if you have many ViewTrees with active
    /// render transforms (scale animations, opacity fades) visible simultaneously.
    ///
    /// # Memory Impact
    ///
    /// Each target uses approximately `width × height × 4` bytes. At 1080p,
    /// that's ~8MB per target. Setting this to 8 would allow ~64MB of RTT memory.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Allow up to 8 concurrent RTT ViewTrees
    /// compositor.set_max_view_tree_targets(8);
    /// ```
    pub fn set_max_view_tree_targets(&mut self, max: usize) {
        if let Some(resources) = self.resources.as_mut() {
            resources.view_tree_targets.set_max_active(max);
        }
    }

    /// Returns the current maximum number of concurrent ViewTree render targets.
    pub fn max_view_tree_targets(&self) -> usize {
        self.resources
            .as_ref()
            .map(|r| r.view_tree_targets.max_active())
            .unwrap_or(crate::compositor::resources::DEFAULT_MAX_ACTIVE_TARGETS)
    }

    /// Blits one finished screen into the scene at where it has slid to.
    ///
    /// The target holds premultiplied alpha (it was cleared transparent), and
    /// the layer transform's scale shows up as `dest_rect` differing in size
    /// from the texture.
    ///
    /// The destination snaps to whole physical pixels. A slide offset is a
    /// spring value, so it is fractional on almost every frame, and a
    /// fractional destination resamples the texture — softening every glyph and
    /// edge the SDF pipeline had just rasterized sharply. Sub-pixel position
    /// error at slide speeds is imperceptible where that softening is not, and
    /// the transition hands off to the live tree at rest. Same tradeoff, and
    /// the same reason, as the scroll content-layer cache's snapped blits. An
    /// unscaled screen therefore composites as an exact 1:1 texel copy; a
    /// scaled one resamples, because scaling is resampling.
    ///
    /// Freshly rendered and cache-served screens both come through here, so a
    /// cached frame cannot drift from the frame that captured it.
    #[allow(clippy::too_many_arguments)]
    fn composite_screen(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &crate::compositor::resources::ViewTreeTarget,
        composite: &ScreenComposite,
        scene_view: &wgpu::TextureView,
        scale: f32,
        width: u32,
        height: u32,
    ) {
        let Some(resources) = self.resources.as_ref() else {
            return;
        };
        resources.blit_pipeline.encode_positioned(
            encoder,
            device,
            &crate::backend::pipelines::BlitPositionedParams {
                source_premultiplied: true,
                source: &target.view,
                target: scene_view,
                source_rect: [0.0, 0.0, 1.0, 1.0],
                dest_rect: [
                    (composite.dest_rect[0] * scale).round(),
                    (composite.dest_rect[1] * scale).round(),
                    composite.dest_rect[2] * scale,
                    composite.dest_rect[3] * scale,
                ],
                viewport_size: [width as f32, height as f32],
                opacity: composite.opacity,
                corner_radii: [0.0; 4],
                clear: false,
            },
        );
    }

    /// Renders the quad groups `matches` selects into an offscreen target, in
    /// document order, dispatching per group:
    ///
    /// * plain groups — one content pass over the group's instance range;
    /// * backdrop groups — per-stratum passes with blur sub-passes
    ///   interleaved, sampling the target itself (the strata rendered so far);
    /// * stencil-clipped groups — the same write-then-test passes the main
    ///   target uses, against a transient stencil buffer sized to this
    ///   texture (attachment dimensions must match the color target), with
    ///   stencil-tested backdrop composites so blur can't spill outside the
    ///   clip shape.
    ///
    /// Per-group passes keep document order exact — a stencil group must
    /// paint above earlier plain content and below later content, exactly as
    /// the uncached path would.
    ///
    /// Two callers, one contract. A cached scroll container selects one
    /// container key and z-band, and re-renders rarely under coverage validity,
    /// so the extra pass overhead and the transient stencil allocation are not
    /// hot-path costs. A screen of an in-flight transition selects one screen
    /// layer and z-band. Both need the same thing: everything inside the
    /// subtree, at full fidelity, in a texture — which is also what makes the
    /// subtree an isolated layer, since a backdrop stratum inside it can only
    /// sample what this target already holds.
    // unused_assignments: the final `ensure_cleared!` invocation's
    // Clear → Load flip is intentionally dead; earlier invocations read it.
    #[allow(clippy::too_many_arguments, unused_assignments)]
    fn render_groups_to_layer_target(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &std::sync::Arc<crate::compositor::resources::ViewTreeTarget>,
        matches: impl Fn(&ClippedGroupRange) -> bool,
        clear_rtt: bool,
        group_ranges: &[ClippedGroupRange],
        rtt_frame_uniforms_offset: u32,
        origin: [f32; 2],
        needs_stencil: bool,
        textures: Option<&crate::backend::textures::TextureManager>,
        time: f32,
        scale: f32,
    ) -> Result<(), CompositorError> {
        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        let matches = |gr: &&ClippedGroupRange| -> bool { matches(gr) };

        // Transient stencil buffer for this subtree's stencil groups. The
        // main pass's clip_stencil_buffer is window-sized and can't attach to
        // a smaller color target.
        let any_stencil = group_ranges
            .iter()
            .filter(matches)
            .any(|gr| gr.has_stencil && gr.stencil_count > 0);
        let scroll_stencil = if any_stencil && needs_stencil {
            crate::backend::render_targets::DepthStencilBuffer::new(
                &device,
                target.width,
                target.height,
                crate::backend::render_targets::DepthStencilMode::StencilOnly,
                Some("Layer Target Stencil Buffer"),
            )
            .ok()
        } else {
            None
        };

        // The first band into this RTT clears; later bands compose over the
        // earlier ones (and over any text band drawn between them).
        let mut load_op: wgpu::LoadOp<wgpu::Color> = if clear_rtt {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };
        // Clears the RTT explicitly when no content pass has done it yet —
        // stencil and backdrop passes load the color attachment.
        macro_rules! ensure_cleared {
            () => {
                if matches!(load_op, wgpu::LoadOp::Clear(_)) {
                    let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Scroll RTT Clear"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target.view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    load_op = wgpu::LoadOp::Load;
                }
            };
        }

        for gr in group_ranges.iter().filter(matches) {
            if gr.has_stencil {
                // Stencil groups whose pipelines aren't available render
                // nowhere on the main target either (needs_stencil gating);
                // skip identically rather than draw unclipped.
                let Some(ds) = scroll_stencil.as_ref() else {
                    continue;
                };
                if gr.stencil_count == 0 {
                    continue;
                }
                ensure_cleared!();

                // Pass 1: clear stencil and write the clip shapes.
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let stencil_write = resources.sdf_stencil_write.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed(
                            "stencil write pipeline not initialized".into(),
                        )
                    })?;
                    let mut stencil_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Scroll RTT Stencil Write Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target.view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: Some(ds.as_stencil_attachment(true)),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    stencil_pass.set_pipeline(stencil_write.pipeline());
                    stencil_pass.set_stencil_reference(stencil_write.stencil_reference());
                    stencil_pass.set_bind_group(
                        0,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                        &[],
                    );
                    stencil_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    stencil_pass.set_bind_group(
                        2,
                        resources.sdf_pipeline.frame_uniforms_bind_group(),
                        &[rtt_frame_uniforms_offset],
                    );
                    stencil_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    stencil_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                    stencil_pass.draw(0..6, gr.stencil_start..gr.stencil_start + gr.stencil_count);
                }

                // Pass 2: content strata, stencil-tested; backdrop composites
                // between strata are stencil-tested too.
                for stratum in &gr.strata {
                    if stratum.count > 0 {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let stencil_test =
                            resources.sdf_stencil_test.as_ref().ok_or_else(|| {
                                CompositorError::RenderFailed(
                                    "stencil test pipeline not initialized".into(),
                                )
                            })?;
                        let mut content_pass =
                            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("Lumina Scroll RTT Stencil Content Pass"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: &target.view,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                    depth_slice: None,
                                })],
                                depth_stencil_attachment: Some(ds.as_stencil_attachment(false)),
                                timestamp_writes: None,
                                occlusion_query_set: None,
                                multiview_mask: None,
                            });
                        content_pass.set_pipeline(stencil_test.pipeline());
                        content_pass.set_stencil_reference(stencil_test.stencil_reference());
                        content_pass.set_bind_group(
                            1,
                            &resources.materials_gradients_bind_group,
                            &[],
                        );
                        content_pass.set_bind_group(
                            2,
                            resources.sdf_pipeline.frame_uniforms_bind_group(),
                            &[rtt_frame_uniforms_offset],
                        );
                        content_pass
                            .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                        content_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                        crate::compositor::texture_batching::draw_textured_instances(
                            &mut content_pass,
                            &self.state.scaled_quad_buffer,
                            stratum.start,
                            stratum.count,
                            &resources.materials,
                            textures,
                            None,
                            resources.sdf_pipeline.dummy_texture_bind_group(),
                        );
                    }

                    if !stratum.backdrop_regions.is_empty() {
                        let stencil_reference = {
                            let resources = self
                                .resources
                                .as_ref()
                                .ok_or(CompositorError::NotInitialized)?;
                            resources
                                .sdf_stencil_test
                                .as_ref()
                                .map(|p| p.stencil_reference())
                                .unwrap_or(1)
                        };
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        let source_view = target.view.clone();
                        crate::compositor::render::backdrop_subpass::run_backdrop_sub_pass(
                            resources,
                            &device,
                            &queue,
                            encoder,
                            &stratum.backdrop_regions,
                            &stratum.region_indices,
                            &source_view,
                            (target.width, target.height),
                            crate::compositor::render::backdrop_subpass::BackdropCompositeTarget::ScrollRtt {
                                view: &target.view,
                                physical_dims: (target.width, target.height),
                                stencil_test: Some(
                                    crate::compositor::render::backdrop_subpass::StencilTestParams {
                                        depth_stencil_view: &ds.view,
                                        stencil_reference,
                                    },
                                ),
                            },
                            time,
                            scale,
                        )?;
                    }
                }
            } else if gr.has_alpha_mask
                && gr.filter.is_none()
                && gr.alpha_mask.as_ref().is_some_and(|m| {
                    (m.bounds[2] * scale).ceil() >= 1.0 && (m.bounds[3] * scale).ceil() >= 1.0
                })
                && gr.content_count() > 0
            {
                // Alpha-masked group: the full SDF mask path the main target
                // uses — content into a pool RTT in mask-local space, with
                // backdrop composites between strata, the mask shape into
                // the pool's mask texture, then a masked blit into the layer
                // target. Rounded clips inside cached containers render
                // rounded, not square, and a frosted chip inside them keeps
                // its blur. Rendered standalone (no coalescing): re-renders
                // into a layer target are rare, so the batching optimization
                // isn't worth a second copy of that machinery here.
                ensure_cleared!();

                // Guarded by the `alpha_mask.is_some()` arm above.
                let Some(mask_region) = gr.alpha_mask.clone() else {
                    continue;
                };
                let mask_x = (mask_region.bounds[0] * scale) as u32;
                let mask_y = (mask_region.bounds[1] * scale) as u32;
                let mask_w = (mask_region.bounds[2] * scale).ceil() as u32;
                let mask_h = (mask_region.bounds[3] * scale).ceil() as u32;

                // Lazily initialize the mask pipelines and pool (the main
                // pass only initializes them when *it* sees a mask group).
                {
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    if resources.sdf_mask_write.is_none() {
                        resources.sdf_mask_write =
                            Some(resources.sdf_pipeline.create_mask_write_variant(&device));
                    }
                    if resources.masked_blit.is_none() {
                        resources.masked_blit =
                            Some(resources.blit_pipeline.create_masked_variant(
                                &device,
                                resources.sdf_pipeline.surface_format(),
                            ));
                    }
                    if resources.alpha_mask_pool.is_none() {
                        resources.alpha_mask_pool =
                            Some(crate::compositor::resources::AlphaMaskTargetPool::new(
                                resources.sdf_pipeline.surface_format(),
                            ));
                    }
                }

                let target_idx = {
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    let pool = resources.alpha_mask_pool.as_mut().ok_or_else(|| {
                        CompositorError::RenderFailed("alpha mask pool not initialized".into())
                    })?;
                    pool.acquire(&device, mask_w, mask_h).ok_or_else(|| {
                        CompositorError::RenderFailed("alpha mask target pool exhausted".into())
                    })?
                };

                // The mask shape instance, pre-scaled to physical pixels and
                // appended to the foreground buffer (the writer owns the
                // per-frame cursor, so this can't clobber the main pass's
                // mask instances).
                // The mask-write shader reads the feather width from the
                // mask color's alpha channel — same contract as the main
                // pass's mask quads.
                let mask_quad = crate::api::Quad {
                    position: [0.0, 0.0, 0.5],
                    size: [mask_w as f32, mask_h as f32],
                    style: crate::api::Style::new()
                        .background(crate::api::Color::linear(
                            1.0,
                            1.0,
                            1.0,
                            mask_region.feather * scale,
                        ))
                        .corner_radii([
                            mask_region.corner_radii[0] * scale,
                            mask_region.corner_radii[1] * scale,
                            mask_region.corner_radii[2] * scale,
                            mask_region.corner_radii[3] * scale,
                        ])
                        .shape(mask_region.shape),
                    render_layer: Default::default(),
                    camera: None,
                };
                let mask_instances = self.convert_quads(&[mask_quad]);
                let (mask_instance_start, mask_instance_count) = {
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    let compact: Vec<crate::backend::buffers::CompactInstance> = mask_instances
                        .iter()
                        .map(|q| {
                            let style = crate::backend::buffers::InstanceStyle::from_quad(q);
                            let style_id = resources.styles.add_or_get(style);
                            crate::backend::buffers::CompactInstance::from_quad(q, style_id)
                        })
                        .collect();
                    let base = resources
                        .foreground_buffer
                        .append_writer(&device)
                        .write(&queue, &compact);
                    let style_sync = resources
                        .styles
                        .sync(&device, &queue)
                        .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
                    if style_sync.needs_bind_group_rebuild() {
                        resources.materials_gradients_bind_group = resources
                            .sdf_pipeline
                            .create_materials_gradients_bind_group(
                                &device,
                                resources.materials.gpu_buffer(),
                                resources.gradients.gpu_buffer(),
                                resources.polygons.gpu_buffer(),
                                resources.styles.gpu_buffer(),
                                resources.materials.shadow_gpu_buffer(),
                            );
                    }
                    (base, compact.len() as u32)
                };

                let (rtt_view, mask_view, tex_w, tex_h) = {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let pool_target = resources
                        .alpha_mask_pool
                        .as_ref()
                        .ok_or_else(|| {
                            CompositorError::RenderFailed("alpha mask pool not available".into())
                        })?
                        .get(target_idx);
                    (
                        pool_target.rtt_view.clone(),
                        pool_target.mask_view.clone(),
                        pool_target.width,
                        pool_target.height,
                    )
                };

                // Pass 1: content into the pool RTT, in mask-local space,
                // one pass per stratum with the backdrop sub-pass between
                // strata. A backdrop-free group is a single stratum, so this
                // is also the plain single-pass render.
                let mut mask_local_uniforms =
                    SdfFrameUniforms::without_cursor([mask_w as f32, mask_h as f32], time)
                        .with_blend_space(self.blend_space())
                        .with_debug_mode(self.state.debug_mode)
                        .with_scale(self.state.scale_factor);
                mask_local_uniforms.viewport_offset = [mask_x as f32, mask_y as f32];
                let mask_local_offset = {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    resources
                        .sdf_pipeline
                        .write_frame_uniforms(&queue, &mask_local_uniforms)
                };
                // Group clip as a scissor in pool-texture space (the pool
                // texture may be power-of-2 larger than the mask). `None`
                // means the clip lies entirely outside the texture: nothing
                // to draw, exactly as the main target's mask arm skips it.
                let content_scissor = match gr.clip_rect {
                    Some([x, y, w, h]) => {
                        let scale_x = tex_w as f32 / mask_w as f32;
                        let scale_y = tex_h as f32 / mask_h as f32;
                        let sx = (((x * scale) - mask_x as f32) * scale_x).max(0.0) as u32;
                        let sy = (((y * scale) - mask_y as f32) * scale_y).max(0.0) as u32;
                        let sw = ((w * scale) * scale_x).ceil() as u32;
                        let sh = ((h * scale) * scale_y).ceil() as u32;
                        super::clamp_scissor_rect(sx, sy, sw, sh, tex_w, tex_h)
                    }
                    None => Some((0, 0, tex_w, tex_h)),
                };
                // The composite runs in the pool's pixels; this group's
                // regions were shifted into the layer target's space up
                // front, so the mask origin is re-based the same way — the
                // uniform prep built the identical transform.
                let composite_transform =
                    crate::compositor::render::backdrop_subpass::RttCoordinateTransform::alpha_mask_pool_px(
                        (mask_x, mask_y),
                        (mask_w, mask_h),
                    )
                    .in_layer_space(origin);
                debug_assert_eq!(
                    composite_transform.target_dims,
                    (tex_w, tex_h),
                    "alpha-mask pool texture size must match the prepared uniforms"
                );

                let mut rtt_cleared = false;
                for stratum in &gr.strata {
                    if stratum.count > 0
                        && let Some((cx, cy, cw, ch)) = content_scissor
                    {
                        let load = if rtt_cleared {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        };
                        rtt_cleared = true;
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let mut rtt_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("Scroll RTT Alpha Mask Content Pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &rtt_view,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load,
                                    store: wgpu::StoreOp::Store,
                                },
                                depth_slice: None,
                            })],
                            depth_stencil_attachment: None,
                            timestamp_writes: None,
                            occlusion_query_set: None,
                            multiview_mask: None,
                        });
                        rtt_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                        rtt_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                        rtt_pass.set_bind_group(
                            2,
                            resources.sdf_pipeline.frame_uniforms_bind_group(),
                            &[mask_local_offset],
                        );
                        rtt_pass
                            .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                        rtt_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                        rtt_pass.set_scissor_rect(cx, cy, cw, ch);
                        crate::compositor::texture_batching::draw_textured_instances(
                            &mut rtt_pass,
                            &self.state.scaled_quad_buffer,
                            stratum.start,
                            stratum.count,
                            &resources.materials,
                            textures,
                            None,
                            resources.sdf_pipeline.dummy_texture_bind_group(),
                        );
                    }

                    if !stratum.backdrop_regions.is_empty() {
                        // A composite before any content pass (a backdrop
                        // quad first in the group) must not land on an
                        // uninitialized texture — and the next stratum's
                        // pass loads rather than clears, so the composite
                        // survives it.
                        if !rtt_cleared {
                            clear_to_transparent(
                                encoder,
                                &rtt_view,
                                "Scroll RTT Alpha Mask Clear (pre-backdrop)",
                            );
                            rtt_cleared = true;
                        }
                        // The blur source is the layer target itself — the
                        // strata rendered so far, in document order. Like the
                        // main target's mask arm, it doesn't see this group's
                        // own earlier strata (they are still in the pool).
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        let source_view = target.view.clone();
                        crate::compositor::render::backdrop_subpass::run_backdrop_sub_pass(
                            resources,
                            &device,
                            &queue,
                            encoder,
                            &stratum.backdrop_regions,
                            &stratum.region_indices,
                            &source_view,
                            (target.width, target.height),
                            crate::compositor::render::backdrop_subpass::BackdropCompositeTarget::Rtt {
                                view: &rtt_view,
                                transform: composite_transform,
                            },
                            time,
                            scale,
                        )?;
                    }
                }
                // A group whose every stratum was skipped still blits the
                // pool texture below; it must hold transparent, not stale
                // content.
                if !rtt_cleared {
                    clear_to_transparent(encoder, &rtt_view, "Scroll RTT Alpha Mask Clear");
                }

                // Pass 2: the mask shape into the pool's mask texture.
                let mask_uniforms =
                    SdfFrameUniforms::without_cursor([mask_w as f32, mask_h as f32], time)
                        .with_blend_space(self.blend_space())
                        .with_debug_mode(self.state.debug_mode)
                        .with_scale(self.state.scale_factor);
                let mask_uniforms_offset = {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    resources
                        .sdf_pipeline
                        .write_frame_uniforms(&queue, &mask_uniforms)
                };
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let mask_write_pipeline =
                        resources.sdf_mask_write.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed(
                                "mask write pipeline not initialized".into(),
                            )
                        })?;
                    let mut mask_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Scroll RTT Alpha Mask Write Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &mask_view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    mask_pass.set_pipeline(mask_write_pipeline.pipeline());
                    mask_pass.set_bind_group(
                        0,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                        &[],
                    );
                    mask_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    mask_pass.set_bind_group(
                        2,
                        resources.sdf_pipeline.frame_uniforms_bind_group(),
                        &[mask_uniforms_offset],
                    );
                    mask_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    mask_pass.set_vertex_buffer(1, resources.foreground_buffer.slice());
                    mask_pass.draw(
                        0..6,
                        mask_instance_start..mask_instance_start + mask_instance_count,
                    );
                }

                // Pass 3: masked blit into the scroll RTT, dest translated
                // into its space.
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let masked_blit = resources.masked_blit.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed("masked blit pipeline not initialized".into())
                    })?;
                    masked_blit.encode(
                        encoder,
                        &device,
                        &crate::backend::pipelines::MaskedBlitParams {
                            source: &rtt_view,
                            mask: &mask_view,
                            target: &target.view,
                            source_rect: [0.0, 0.0, 1.0, 1.0],
                            dest_rect: [
                                mask_x as f32 - origin[0],
                                mask_y as f32 - origin[1],
                                mask_w as f32,
                                mask_h as f32,
                            ],
                            viewport_size: [target.width as f32, target.height as f32],
                            opacity: 1.0,
                            corner_radii: [0.0; 4],
                            clear: false,
                        },
                    );
                }
            } else if gr.has_backdrop() {
                // Backdrop group: per-stratum passes with blur sub-passes
                // interleaved, sampling the RTT itself — that's where the
                // strata rendered so far live.
                for stratum in &gr.strata {
                    if stratum.count > 0 {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let mut render_pass =
                            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("Lumina Scroll RTT Backdrop Stratum Pass"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: &target.view,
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
                                multiview_mask: None,
                            });
                        render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                        render_pass.set_bind_group(
                            1,
                            &resources.materials_gradients_bind_group,
                            &[],
                        );
                        render_pass.set_bind_group(
                            2,
                            resources.sdf_pipeline.frame_uniforms_bind_group(),
                            &[rtt_frame_uniforms_offset],
                        );
                        render_pass
                            .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                        render_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                        crate::compositor::texture_batching::draw_textured_instances(
                            &mut render_pass,
                            &self.state.scaled_quad_buffer,
                            stratum.start,
                            stratum.count,
                            &resources.materials,
                            textures,
                            None,
                            resources.sdf_pipeline.dummy_texture_bind_group(),
                        );
                        drop(render_pass);
                        load_op = wgpu::LoadOp::Load;
                    }

                    if !stratum.backdrop_regions.is_empty() {
                        ensure_cleared!();
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        let source_view = target.view.clone();
                        crate::compositor::render::backdrop_subpass::run_backdrop_sub_pass(
                            resources,
                            &device,
                            &queue,
                            encoder,
                            &stratum.backdrop_regions,
                            &stratum.region_indices,
                            &source_view,
                            (target.width, target.height),
                            crate::compositor::render::backdrop_subpass::BackdropCompositeTarget::ScrollRtt {
                                view: &target.view,
                                physical_dims: (target.width, target.height),
                                stencil_test: None,
                            },
                            time,
                            scale,
                        )?;
                        load_op = wgpu::LoadOp::Load;
                    }
                }
            } else {
                // Plain (or alpha-mask, until slice 4.2) group: one content
                // pass over the group's instance range.
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Content Layer RTT Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target.view,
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
                    multiview_mask: None,
                });
                render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                render_pass.set_bind_group(
                    2,
                    resources.sdf_pipeline.frame_uniforms_bind_group(),
                    &[rtt_frame_uniforms_offset],
                );
                render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, resources.background_buffer.slice());
                crate::compositor::texture_batching::draw_textured_instances(
                    &mut render_pass,
                    &self.state.scaled_quad_buffer,
                    gr.content_start(),
                    gr.content_count(),
                    &resources.materials,
                    textures,
                    None,
                    resources.sdf_pipeline.dummy_texture_bind_group(),
                );
                drop(render_pass);
                load_op = wgpu::LoadOp::Load;
            }
        }

        // A container whose only matching groups were skipped (stencil
        // pipelines unavailable) must still start from a cleared texture.
        ensure_cleared!();
        Ok(())
    }

    /// Resets the ViewTree target pool for the next frame.
    ///
    /// Call at the end of each frame to return all acquired targets to the pool.
    /// This must be called after all rendering is complete but before starting
    /// the next frame.
    pub fn reset_view_tree_targets(&mut self) {
        if let Some(resources) = self.resources.as_mut() {
            resources.view_tree_targets.reset();
        }
    }
}

/// Renders plain and styled text groups to an arbitrary target texture.
///
/// Free function to avoid borrow conflicts when rendering text to RTT
/// targets. Vibrant text is not handled here — it needs `&mut Compositor`
/// to copy the target for backdrop sampling, so the Phase 0b caller runs it
/// directly after this.
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
fn render_text_groups_to_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    plain_groups: &[(Option<[f32; 4]>, u32, u32)],
    styled_groups: &[(Option<[f32; 4]>, u32, u32)],
    sdf_groups: &[(Option<[f32; 4]>, u32, u32)],
    buffer_capacity: usize,
    width: u32,
    height: u32,
    viewport_offset: [f32; 2],
) -> Result<(), CompositorError> {
    #[cfg(not(feature = "text-sdf"))]
    let _ = sdf_groups; // scalable text fell back to the raster lanes
    // Plain text
    if !plain_groups.is_empty() {
        let text_pipeline = resources
            .text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let text_instance_buffer = resources
            .text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let text_uniforms =
            crate::TextUniforms::new([width as f32, height as f32], viewport_offset)
                .with_blend_space(crate::backend::BlendSpace::of_format(
                    resources.sdf_pipeline.surface_format(),
                ));
        let text_uniforms_offset = text_pipeline.write_uniforms(queue, &text_uniforms);

        let atlas_bind_group_key =
            text_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
        if let Some(atlas_bind_group) =
            text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Lumina Content Layer Text RTT"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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
                multiview_mask: None,
            });

            render_pass.set_pipeline(text_pipeline.pipeline());
            render_pass.set_bind_group(
                0,
                text_pipeline.uniform_bind_group(),
                &[text_uniforms_offset],
            );
            render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
            render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, text_instance_buffer.slice(..));

            for &(_clip_bounds, start, count) in plain_groups {
                let clamped_start = start.min(buffer_capacity as u32);
                let clamped_count = count.min(buffer_capacity as u32 - clamped_start);
                if clamped_count == 0 {
                    continue;
                }

                render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
            }
        }
    }

    // Styled text
    if !styled_groups.is_empty() {
        let styled_pipeline = resources
            .styled_text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let styled_instance_buffer = resources
            .styled_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let text_uniforms =
            crate::TextUniforms::new([width as f32, height as f32], viewport_offset)
                .with_blend_space(crate::backend::BlendSpace::of_format(
                    resources.sdf_pipeline.surface_format(),
                ));
        let text_uniforms_offset = styled_pipeline.write_uniforms(queue, &text_uniforms);

        let atlas_bind_group_key =
            styled_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
        if let Some(atlas_bind_group) =
            styled_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Lumina Content Layer Styled Text RTT"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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
                multiview_mask: None,
            });

            render_pass.set_pipeline(styled_pipeline.pipeline());
            render_pass.set_bind_group(
                0,
                styled_pipeline.uniform_bind_group(),
                &[text_uniforms_offset],
            );
            render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
            render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, styled_instance_buffer.slice(..));

            for &(_clip_bounds, start, count) in styled_groups {
                let clamped_start = start.min(buffer_capacity as u32);
                let clamped_count = count.min(buffer_capacity as u32 - clamped_start);
                if clamped_count == 0 {
                    continue;
                }

                render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
            }
        }
    }

    // SDF (scalable) text
    #[cfg(feature = "text-sdf")]
    if !sdf_groups.is_empty() {
        let sdf_text_pipeline = resources
            .sdf_text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let sdf_atlas = resources
            .sdf_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let sdf_instance_buffer = resources
            .sdf_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let sdf_uniforms = crate::backend::pipelines::SdfTextUniforms::new(
            [width as f32, height as f32],
            [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
            4.0, // SDF range - should match generator config
        )
        .with_blend_space(crate::backend::BlendSpace::of_format(
            resources.sdf_pipeline.surface_format(),
        ))
        .with_viewport_offset(viewport_offset);
        let sdf_uniforms_offset = sdf_text_pipeline.write_uniforms(queue, &sdf_uniforms);

        let atlas_bind_group_key =
            sdf_text_pipeline.ensure_atlas_bind_group_cached(device, sdf_atlas.texture_view());
        if let Some(atlas_bind_group) =
            sdf_text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Lumina Content Layer SDF Text RTT"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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
                multiview_mask: None,
            });

            render_pass.set_pipeline(sdf_text_pipeline.pipeline());
            render_pass.set_bind_group(
                0,
                sdf_text_pipeline.uniform_bind_group(),
                &[sdf_uniforms_offset],
            );
            render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
            render_pass.set_vertex_buffer(0, sdf_text_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, sdf_instance_buffer.slice(..));

            for &(_clip_bounds, start, count) in sdf_groups {
                let clamped_start = start.min(buffer_capacity as u32);
                let clamped_count = count.min(buffer_capacity as u32 - clamped_start);
                if clamped_count == 0 {
                    continue;
                }

                render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
            }
        }
    }

    Ok(())
}

/// Encodes a pass that clears `view` to transparent black and draws nothing —
/// how an offscreen layer is initialised when its first content pass is not
/// the first thing written into it.
/// The views the layer-filter arm needs of one scratch target: the base level to
/// draw into and sample from, and — for a chain with a progressive blur — the
/// whole mip chain the pyramid passes read and write.
struct ScratchLayer {
    base: wgpu::TextureView,
    all: wgpu::TextureView,
    levels: Vec<wgpu::TextureView>,
}

impl ScratchLayer {
    fn of(target: &crate::compositor::resources::ViewTreeTarget) -> Self {
        Self {
            base: target.level_views[0].clone(),
            all: target.view.clone(),
            levels: target.level_views.clone(),
        }
    }

    fn pyramid(&self, width: u32, height: u32) -> crate::backend::pipelines::PyramidTarget<'_> {
        crate::backend::pipelines::PyramidTarget {
            view: &self.all,
            level_views: &self.levels,
            width,
            height,
        }
    }
}

fn clear_to_transparent(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    label: &'static str,
) {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

/// Renders pre-accumulated glyph runs into an offscreen RTT in RTT-local space.
///
/// The text-into-a-subtree-RTT primitive: `plain_groups`/`styled_groups` are
/// `(clip, start, count)` ranges into the shared text instance buffers whose
/// positions were already shifted into the target's local space, and
/// `(width, height)` is the RTT's size, used as the projection viewport. Draws
/// with `LoadOp::Load`, so it composites over content already in the target (the
/// layer's quad pass).
///
/// Each pass writes its own dynamic-offset uniform slot (`write_uniforms`):
/// an RTT viewport differs from the main pass's, and buffer writes are
/// immediate while passes are deferred, so sharing one write would let the
/// last pass's viewport win for both.
///
/// The layer-filter arm is the first caller; the alpha-mask arm (whose RTT text
/// is the analogous follow-up) can adopt it unchanged — only its CPU-side text
/// association and mask-clip semantics differ.
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
fn render_text_ranges_to_rtt(
    resources: &CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    plain_groups: &[(Option<[f32; 4]>, u32, u32)],
    styled_groups: &[(Option<[f32; 4]>, u32, u32)],
    sdf_groups: &[(Option<[f32; 4]>, u32, u32)],
    buffer_capacity: usize,
    width: u32,
    height: u32,
) -> Result<(), CompositorError> {
    #[cfg(not(feature = "text-sdf"))]
    let _ = sdf_groups; // scalable text fell back to the raster lanes
    let uniforms = crate::TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
        .with_blend_space(crate::backend::BlendSpace::of_format(
            resources.sdf_pipeline.surface_format(),
        ));

    // Plain text.
    if !plain_groups.is_empty() {
        let text_pipeline = resources
            .text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let text_instance_buffer = resources
            .text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let text_uniforms_offset = text_pipeline.write_uniforms(queue, &uniforms);

        let atlas_bind_group_key =
            text_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
        if let Some(atlas_bind_group) =
            text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Layer Filter Text RTT"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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
                multiview_mask: None,
            });
            render_pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
            render_pass.set_pipeline(text_pipeline.pipeline());
            render_pass.set_bind_group(
                0,
                text_pipeline.uniform_bind_group(),
                &[text_uniforms_offset],
            );
            render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
            render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, text_instance_buffer.slice(..));

            for &(_clip, start, count) in plain_groups {
                let clamped_start = start.min(buffer_capacity as u32);
                let clamped_count = count.min(buffer_capacity as u32 - clamped_start);
                if clamped_count == 0 {
                    continue;
                }
                render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
            }
        }
    }

    // Styled text (shadow / outline).
    if !styled_groups.is_empty() {
        let styled_pipeline = resources
            .styled_text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let styled_instance_buffer = resources
            .styled_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let text_uniforms_offset = styled_pipeline.write_uniforms(queue, &uniforms);

        let atlas_bind_group_key =
            styled_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
        if let Some(atlas_bind_group) =
            styled_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Layer Filter Styled Text RTT"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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
                multiview_mask: None,
            });
            render_pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
            render_pass.set_pipeline(styled_pipeline.pipeline());
            render_pass.set_bind_group(
                0,
                styled_pipeline.uniform_bind_group(),
                &[text_uniforms_offset],
            );
            render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
            render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, styled_instance_buffer.slice(..));

            for &(_clip, start, count) in styled_groups {
                let clamped_start = start.min(buffer_capacity as u32);
                let clamped_count = count.min(buffer_capacity as u32 - clamped_start);
                if clamped_count == 0 {
                    continue;
                }
                render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
            }
        }
    }

    // SDF (scalable) text. Positions were pre-shifted to RTT-local space, so
    // the viewport offset stays zero (matching the raster passes above).
    #[cfg(feature = "text-sdf")]
    if !sdf_groups.is_empty() {
        let sdf_text_pipeline = resources
            .sdf_text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let sdf_atlas = resources
            .sdf_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let sdf_instance_buffer = resources
            .sdf_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let sdf_uniforms = crate::backend::pipelines::SdfTextUniforms::new(
            [width as f32, height as f32],
            [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
            4.0, // SDF range - should match generator config
        )
        .with_blend_space(crate::backend::BlendSpace::of_format(
            resources.sdf_pipeline.surface_format(),
        ));
        let sdf_uniforms_offset = sdf_text_pipeline.write_uniforms(queue, &sdf_uniforms);

        let atlas_bind_group_key =
            sdf_text_pipeline.ensure_atlas_bind_group_cached(device, sdf_atlas.texture_view());
        if let Some(atlas_bind_group) =
            sdf_text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Layer Filter SDF Text RTT"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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
                multiview_mask: None,
            });
            render_pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
            render_pass.set_pipeline(sdf_text_pipeline.pipeline());
            render_pass.set_bind_group(
                0,
                sdf_text_pipeline.uniform_bind_group(),
                &[sdf_uniforms_offset],
            );
            render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
            render_pass.set_vertex_buffer(0, sdf_text_pipeline.vertex_buffer().slice(..));
            render_pass.set_vertex_buffer(1, sdf_instance_buffer.slice(..));

            for &(_clip, start, count) in sdf_groups {
                let clamped_start = start.min(buffer_capacity as u32);
                let clamped_count = count.min(buffer_capacity as u32 - clamped_start);
                if clamped_count == 0 {
                    continue;
                }
                render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
#[path = "compositor_tests.rs"]
mod compositor_tests;
