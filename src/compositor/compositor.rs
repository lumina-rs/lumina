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
    BlitPipeline, BlurPipeline, ColorMatrixParams, ColorMatrixPipeline, ColorTextPipeline,
    DualFilterPipeline, FeedbackPipeline, KawasePipeline, MaterialPipeline, Pipeline, PipelineSet,
    SdfPipeline, StyledTextPipeline, TextPipeline, VibrantTextPipeline,
};
use crate::backend::render_targets::RenderTargetManager;
use crate::compositor::backdrop::{BackdropNeed, BackdropRegion, with_fallbacks};
use crate::compositor::builder::CompositorBuilder;
use crate::compositor::config::{BackdropConfig, BlurAlgorithm};
use crate::compositor::error::CompositorError;
use crate::compositor::feedback::FeedbackConfig;
use crate::compositor::occlusion::OcclusionTracker;
use crate::compositor::region_blur_pool::{DEFAULT_MAX_REGIONS, RegionBlurPool};
use crate::compositor::resources::{
    AlphaMaskTargets, CompositorResources, InstanceBuffer, ViewTreeTargetPool,
};
use crate::compositor::state::CompositorState;
#[cfg(feature = "text")]
use crate::compositor::text_builder::TextBuilder;
#[cfg(feature = "text")]
use crate::engine::DamageRegion;
#[cfg(feature = "text")]
use crate::layout::PositionedText;
#[cfg(feature = "text")]
use crate::text::{ColorGlyphAtlas, GlyphAtlas, TextRenderer};
#[cfg(feature = "text-sdf")]
use crate::text::{SdfAtlas, SdfGenerator};

/// Screens of texels the layer cache holds. Layers are mostly what shows, so
/// together they rarely pass a screen or two however many there are; four
/// holds a screen of them and their reach, a screen-sized layer on each side
/// of a transition, and layers reaching past the window, which stay whole
/// while they fit.
const CACHED_LAYER_SCREENS: u64 = 4;

/// Screens of texels the layer-filter, isolation and alpha-mask pools each
/// keep of the scratch a frame did not use, for content that comes back.
/// Scratch saves only an allocation, and what the frame used is kept past
/// the limit, so one screen is enough.
pub(super) const IDLE_SCRATCH_SCREENS: u64 = 1;

/// The instance buffers a text draw reads its glyphs from.
#[cfg(feature = "text")]
#[derive(Debug, Clone, Copy)]
pub(super) enum GlyphSource {
    /// The frame's text, uploaded once a frame.
    Frame,
    /// A transformed tree's, appended to the RTT text buffers.
    TransformedTree,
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
        bundled_fonts_only: bool,
        text_locale: Option<&str>,
        glyph_atlas_size: u32,
        glyph_atlas_max_size: u32,
        color_glyph_atlas_size: u32,
        color_glyph_atlas_max_size: u32,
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
            let render_targets = RenderTargetManager::new(&device, width, height, surface_format)?;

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

            // The text API draws plain glyphs as well as styled ones.
            let text_pipeline =
                if (cfg!(feature = "text") && enable_text) || set.contains(Pipeline::Text) {
                    Some(TextPipeline::new(&device, &queue, surface_format))
                } else {
                    None
                };

            let color_text_pipeline = if set.contains(Pipeline::ColorText) {
                Some(ColorTextPipeline::new(&device, &queue, surface_format))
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
                )?)
            } else {
                None
            };

            // High-level text resources (if enabled and text feature available)
            #[cfg(feature = "text")]
            let (
                text_renderer,
                glyph_atlas,
                color_glyph_atlas,
                text_instance_buffer,
                color_text_instance_buffer,
                styled_text_instance_buffer,
                vibrant_text_instance_buffer,
                extra_text_instance_buffer,
                rtt_text_instance_buffer,
                rtt_styled_text_instance_buffer,
            ) = if enable_text {
                let mut tr = if bundled_fonts_only {
                    TextRenderer::new_bundled_with_locale(text_locale)
                } else {
                    TextRenderer::new_with_locale(text_locale)
                };
                tr.set_scale_factor(scale_factor);

                let atlas = GlyphAtlas::new(&device, glyph_atlas_size, glyph_atlas_max_size);
                let color_atlas = ColorGlyphAtlas::new(
                    &device,
                    color_glyph_atlas_size,
                    color_glyph_atlas_max_size,
                );

                // Text buffers start at the quad buffers' capacity and grow
                // within the frame that outgrows them.
                let text_buffer = InstanceBuffer::<TextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina Text Instance Buffer",
                );
                let color_text_buffer = InstanceBuffer::<TextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina Color Text Instance Buffer",
                );
                let styled_buffer = InstanceBuffer::<StyledTextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina Styled Text Instance Buffer",
                );
                let vibrant_buffer = InstanceBuffer::<TextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina Vibrant Text Instance Buffer",
                );
                let extra_buffer = InstanceBuffer::<TextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina Extra Text Instance Buffer",
                );
                let rtt_buffer = InstanceBuffer::<TextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina RTT Text Instance Buffer",
                );
                let rtt_styled_buffer = InstanceBuffer::<StyledTextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina RTT Styled Text Instance Buffer",
                );

                (
                    Some(tr),
                    Some(atlas),
                    Some(color_atlas),
                    Some(text_buffer),
                    Some(color_text_buffer),
                    Some(styled_buffer),
                    Some(vibrant_buffer),
                    Some(extra_buffer),
                    Some(rtt_buffer),
                    Some(rtt_styled_buffer),
                )
            } else {
                (None, None, None, None, None, None, None, None, None, None)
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
                let sdf_buffer = InstanceBuffer::<SdfTextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina SDF Text Instance Buffer",
                );
                // Transformed-tree RTT passes append into their own buffer (see
                // the field docs on CompositorResources).
                let rtt_sdf_buffer = InstanceBuffer::<SdfTextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina RTT SDF Text Instance Buffer",
                );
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
                let [(texture_a, view_a), (texture_b, view_b)] =
                    crate::compositor::resources::feedback_textures(
                        &device,
                        width,
                        height,
                        surface_format,
                    )?;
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

            let styles = crate::backend::style_buffer::StyleBuffer::new(&device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            // Create combined materials + gradients + polygons + styles bind group
            let materials_gradients_bind_group = sdf_pipeline
                .create_materials_gradients_bind_group(
                    &device,
                    materials.gpu_buffer(),
                    gradients.gpu_buffer(),
                    gradients.stops_gpu_buffer(),
                    polygons.gpu_buffer(),
                    styles.gpu_buffer(),
                    materials.shadow_gpu_buffer(),
                );

            Some(CompositorResources {
                sdf_pipeline,
                blit_pipeline,
                render_targets,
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
                #[cfg(feature = "text")]
                vibrant_backdrop: None,
                sdf_mask_write: None,
                masked_blit: None,
                alpha_mask_targets: AlphaMaskTargets::new(surface_format),
                layer_filter_pool: None,
                isolation_scratch: None,
                isolation_sums: None,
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
                color_text_pipeline,
                styled_text_pipeline,
                vibrant_text_pipeline,
                region_blur_pool,
                #[cfg(feature = "text")]
                text_renderer,
                #[cfg(feature = "text")]
                glyph_atlas,
                #[cfg(feature = "text")]
                color_glyph_atlas,
                #[cfg(feature = "text")]
                text_instance_buffer,
                #[cfg(feature = "text")]
                color_text_instance_buffer,
                #[cfg(feature = "text")]
                styled_text_instance_buffer,
                #[cfg(feature = "text")]
                glyph_styles: if enable_text {
                    Some(crate::backend::GlyphStyleBuffer::new(&device)?)
                } else {
                    None
                },
                #[cfg(feature = "text")]
                vibrant_text_instance_buffer,
                #[cfg(feature = "text")]
                extra_text_instance_buffer,
                #[cfg(feature = "text")]
                rtt_text_instance_buffer,
                #[cfg(feature = "text")]
                rtt_styled_text_instance_buffer,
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
                feedback_pipeline,
                feedback_texture_a,
                feedback_texture_b,
                feedback_view_a,
                feedback_view_b,
                color_matrix_pipeline: set
                    .contains(Pipeline::ColorMatrix)
                    .then(|| ColorMatrixPipeline::new(&device, surface_format)),
                view_tree_targets: ViewTreeTargetPool::unbounded(surface_format),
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

            let render_targets = RenderTargetManager::new(device, width, height, format)?;

            let materials = MaterialCache::new(device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            let gradients = crate::backend::gradients::GradientBuffer::new(device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            let polygons = crate::backend::polygon_buffer::PolygonBuffer::new(device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            let styles = crate::backend::style_buffer::StyleBuffer::new(device)
                .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

            // Create combined materials + gradients + polygons + styles bind group
            let materials_gradients_bind_group = sdf_pipeline
                .create_materials_gradients_bind_group(
                    device,
                    materials.gpu_buffer(),
                    gradients.gpu_buffer(),
                    gradients.stops_gpu_buffer(),
                    polygons.gpu_buffer(),
                    styles.gpu_buffer(),
                    materials.shadow_gpu_buffer(),
                );

            self.resources = Some(CompositorResources {
                sdf_pipeline,
                blit_pipeline,
                render_targets,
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
                #[cfg(feature = "text")]
                vibrant_backdrop: None,
                sdf_mask_write: None,
                masked_blit: None,
                alpha_mask_targets: AlphaMaskTargets::new(format),
                layer_filter_pool: None,
                isolation_scratch: None,
                isolation_sums: None,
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
                color_text_pipeline: None,
                styled_text_pipeline: None,
                vibrant_text_pipeline: None,
                region_blur_pool: None,
                // High-level text API not enabled via prewarm_pipelines
                #[cfg(feature = "text")]
                text_renderer: None,
                #[cfg(feature = "text")]
                glyph_atlas: None,
                #[cfg(feature = "text")]
                color_glyph_atlas: None,
                #[cfg(feature = "text")]
                text_instance_buffer: None,
                #[cfg(feature = "text")]
                color_text_instance_buffer: None,
                #[cfg(feature = "text")]
                styled_text_instance_buffer: None,
                #[cfg(feature = "text")]
                glyph_styles: None,
                #[cfg(feature = "text")]
                vibrant_text_instance_buffer: None,
                #[cfg(feature = "text")]
                extra_text_instance_buffer: None,
                #[cfg(feature = "text")]
                rtt_text_instance_buffer: None,
                #[cfg(feature = "text")]
                rtt_styled_text_instance_buffer: None,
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
                // Feedback not enabled via prewarm_pipelines
                feedback_pipeline: None,
                feedback_texture_a: None,
                feedback_texture_b: None,
                feedback_view_a: None,
                feedback_view_b: None,
                color_matrix_pipeline: None,
                view_tree_targets: ViewTreeTargetPool::unbounded(format),
            });
        }

        for pipeline in set.iter() {
            self.ensure_pipeline(device, queue, pipeline)?;
        }
        Ok(())
    }

    /// Builds `pipeline` unless the compositor has it already: what
    /// [`prewarm_pipelines`](Self::prewarm_pipelines) does ahead of time, a
    /// frame does when it first needs the pipeline.
    pub(crate) fn ensure_pipeline(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: Pipeline,
    ) -> Result<(), CompositorError> {
        let format = self
            .state
            .surface_format
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        match pipeline {
            Pipeline::Sdf | Pipeline::Blit => {
                // Already present (required)
            }
            Pipeline::Text => {
                if resources.text_pipeline.is_none() {
                    resources.text_pipeline = Some(TextPipeline::new(device, queue, format));
                }
            }
            Pipeline::ColorText => {
                if resources.color_text_pipeline.is_none() {
                    resources.color_text_pipeline =
                        Some(ColorTextPipeline::new(device, queue, format));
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
                    resources.dual_filter_pipeline = Some(DualFilterPipeline::new(device, format));
                }
            }
            Pipeline::Material => {
                if resources.material_pipeline.is_none() {
                    // The budget itself, not the pool's capacity: the pool
                    // rounds up to a bucket, while the pipeline holds exactly
                    // the regions a frame may blur.
                    let regions = self.state.max_backdrop_regions;
                    let mut pipeline = MaterialPipeline::new(device, queue, format, regions);
                    // The polygon table is rebound to the pipeline only when
                    // it changes, so a table synced before the pipeline
                    // existed would never reach it: polygon-clipped regions
                    // would composite nothing.
                    pipeline.update_polygon_buffer(device, resources.polygons.gpu_buffer());
                    resources.material_pipeline = Some(pipeline);
                    // Pair the pool with the pipeline so downstream
                    // render paths never see a material pipeline without
                    // a matching pool.
                    if resources.region_blur_pool.is_none() {
                        let (blur_w, blur_h) = crate::compositor::region_blur_pool::slot_size_for(
                            self.state.physical_size,
                            self.state.backdrop_config.capture_scale,
                        );
                        resources.region_blur_pool = Some(RegionBlurPool::new(
                            device, regions, blur_w, blur_h, format,
                        )?);
                    }
                }
            }
            Pipeline::VibrantText => {
                resources.ensure_vibrant_text_pipeline(device, queue);
            }
            Pipeline::Feedback => {
                if resources.feedback_pipeline.is_none() {
                    let (width, height) = self.state.physical_size;
                    resources.create_feedback_textures(device, width, height, format)?;
                    resources.feedback_pipeline = Some(FeedbackPipeline::new(device, format));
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
                // Built with the text API (`with_text`), which nothing draws
                // SDF text without.
            }
        }
        Ok(())
    }

    /// Builds what a frame's backdrop `regions` draw with that the compositor
    /// does not have yet: the material pipeline with its blur pool, and every
    /// blur pipeline a region's algorithm can be drawn with.
    pub(crate) fn ensure_backdrop_pipelines<'r>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        regions: impl IntoIterator<Item = &'r BackdropRegion>,
    ) -> Result<(), CompositorError> {
        self.ensure_pipeline(device, queue, Pipeline::Material)?;
        for region in regions {
            // Kawase escalates to DualFilter past its reach, and DualFilter
            // falls back to Kawase for a region too small for its pyramid.
            let blur: &[Pipeline] = match region.config.algorithm {
                BlurAlgorithm::Gaussian => &[Pipeline::Blur],
                BlurAlgorithm::Kawase | BlurAlgorithm::DualFilter => {
                    &[Pipeline::Kawase, Pipeline::DualFilter]
                }
            };
            for &pipeline in blur {
                self.ensure_pipeline(device, queue, pipeline)?;
            }
        }
        Ok(())
    }

    /// Returns which pipelines the compositor has built, prewarmed or in the
    /// first frame that needed them.
    pub fn initialized_pipelines(&self) -> PipelineSet {
        let Some(resources) = &self.resources else {
            return PipelineSet::empty();
        };
        PipelineSet::all()
            .iter()
            .filter(|&pipeline| resources.has_pipeline(pipeline))
            .fold(PipelineSet::empty(), PipelineSet::with)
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

        let render_targets = RenderTargetManager::new(&device, width, height, format)?;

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
            )?)
        };

        let materials = MaterialCache::new(&device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let gradients = crate::backend::gradients::GradientBuffer::new(&device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let polygons = crate::backend::polygon_buffer::PolygonBuffer::new(&device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let styles = crate::backend::style_buffer::StyleBuffer::new(&device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        // Create combined materials + gradients + polygons + styles bind group
        let materials_gradients_bind_group = sdf_pipeline.create_materials_gradients_bind_group(
            &device,
            materials.gpu_buffer(),
            gradients.gpu_buffer(),
            gradients.stops_gpu_buffer(),
            polygons.gpu_buffer(),
            styles.gpu_buffer(),
            materials.shadow_gpu_buffer(),
        );

        let resources = CompositorResources {
            sdf_pipeline,
            blit_pipeline,
            render_targets,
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
            #[cfg(feature = "text")]
            vibrant_backdrop: None,
            sdf_mask_write: None,
            masked_blit: None,
            alpha_mask_targets: AlphaMaskTargets::new(format),
            layer_filter_pool: None,
            isolation_scratch: None,
            isolation_sums: None,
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
            color_text_pipeline: None,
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
            color_glyph_atlas: None,
            #[cfg(feature = "text")]
            text_instance_buffer: None,
            #[cfg(feature = "text")]
            color_text_instance_buffer: None,
            #[cfg(feature = "text")]
            styled_text_instance_buffer: None,
            #[cfg(feature = "text")]
            glyph_styles: None,
            #[cfg(feature = "text")]
            vibrant_text_instance_buffer: None,
            #[cfg(feature = "text")]
            extra_text_instance_buffer: None,
            #[cfg(feature = "text")]
            rtt_text_instance_buffer: None,
            #[cfg(feature = "text")]
            rtt_styled_text_instance_buffer: None,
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
            // Feedback not enabled via from_device
            feedback_pipeline: None,
            feedback_texture_a: None,
            feedback_texture_b: None,
            feedback_view_a: None,
            feedback_view_b: None,
            color_matrix_pipeline: None,
            view_tree_targets: ViewTreeTargetPool::unbounded(format),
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
        // Cached blurs were captured at the old density.
        self.state.blur_cache.clear();
        self.state.scene_damage.request_full_redraw();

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

    /// Sets whether raster glyphs are fitted to the pixel grid (see
    /// [`GlyphHinting`](crate::text::GlyphHinting)). Takes effect on the next
    /// frame; does nothing without text support.
    #[cfg(feature = "text")]
    pub fn set_glyph_hinting(&mut self, hinting: crate::text::GlyphHinting) {
        self.state.blur_cache.clear();
        self.state.scene_damage.request_full_redraw();
        if let Some(ref mut resources) = self.resources
            && let Some(ref mut text_renderer) = resources.text_renderer
        {
            text_renderer.set_glyph_hinting(hinting);
        }
    }

    /// Sets whether glyphs are drawn heavier than their outlines (see
    /// [`GlyphDilation`](crate::text::GlyphDilation)). Takes effect on the
    /// next frame; does nothing without text support.
    #[cfg(feature = "text")]
    pub fn set_glyph_dilation(&mut self, dilation: crate::text::GlyphDilation) {
        self.state.blur_cache.clear();
        self.state.scene_damage.request_full_redraw();
        if let Some(ref mut resources) = self.resources
            && let Some(ref mut text_renderer) = resources.text_renderer
        {
            text_renderer.set_glyph_dilation(dilation);
        }
    }

    /// Sets the space glyph coverage is blended in on a target that blends
    /// in linear light (an sRGB or float format). Takes effect on the next
    /// frame.
    ///
    /// [`BlendSpace::Srgb`](crate::backend::BlendSpace::Srgb), the default,
    /// gives text the weight every platform's has: a glyph's part-covered
    /// pixels store what a blend of encoded values stores, from the text's
    /// colour and its paper (`math::text_blend`).
    /// [`BlendSpace::Linear`](crate::backend::BlendSpace::Linear) blends
    /// coverage as it is, mixing light: dark text on light comes out
    /// thinner and light text on dark heavier, the more the smaller it is.
    ///
    /// A target that blends encoded values (a raw 8-bit format) already
    /// blends text as `Srgb` does and ignores this.
    #[cfg(feature = "text")]
    pub fn set_text_blend_space(&mut self, space: crate::backend::BlendSpace) {
        self.state.text_blend_space = space;
    }

    /// The space glyph coverage is blended in (see
    /// [`set_text_blend_space`](Self::set_text_blend_space)).
    #[cfg(feature = "text")]
    pub fn text_blend_space(&self) -> crate::backend::BlendSpace {
        self.state.text_blend_space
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

    /// What frames rendered since the last call dropped or drew
    /// approximately; the report starts over empty.
    ///
    /// Take it once per frame, after the frame is drawn: a frame's drops
    /// can happen before its render call (a transformed tree that found no
    /// target, an image that failed to decode), so the report spans from one
    /// take to the next rather than one render call. A
    /// [`Renderer`](crate::Renderer) and a
    /// [`HeadlessContext`](crate::HeadlessContext) take it for you; a caller
    /// driving the compositor directly takes it itself.
    pub fn take_fidelity_report(&mut self) -> super::FidelityReport {
        #[cfg(feature = "text")]
        if let Some(text) = self
            .resources
            .as_mut()
            .and_then(|r| r.text_renderer.as_mut())
        {
            let skipped = text.take_skipped_glyphs();
            let stretched = text.take_degraded_glyphs();
            self.state
                .fidelity
                .note_dropped(super::Dropped::Glyph, skipped);
            self.state
                .fidelity
                .note_degraded(super::Degraded::Glyph, stretched);
        }
        std::mem::take(&mut self.state.fidelity)
    }

    /// Counts `count` of `kind` as dropped from the current frame.
    pub(crate) fn note_dropped(&mut self, kind: super::Dropped, count: usize) {
        self.state.fidelity.note_dropped(kind, count);
    }

    /// Counts `count` of `kind` as drawn approximately in the current frame.
    pub(crate) fn note_degraded(&mut self, kind: super::Degraded, count: usize) {
        self.state.fidelity.note_degraded(kind, count);
    }

    /// Counts the quads among `quads` that ask for a backdrop composite, for
    /// a render call that composites none. A backdrop that falls back asks
    /// only for its fallback, which such a call draws
    /// ([`with_transparency_fallbacks`](Self::with_transparency_fallbacks)).
    pub(crate) fn note_backdrops_without_a_pass(&mut self, quads: &[QuadInstance]) {
        let Some(resources) = self.resources.as_ref() else {
            return;
        };
        let asking = quads
            .iter()
            .filter(|quad| {
                BackdropNeed::of(
                    quad,
                    resources.materials.get(quad.material_id),
                    self.state.backdrop_config,
                    self.state.preferences,
                ) == BackdropNeed::Composite
            })
            .count();
        self.note_dropped(super::Dropped::SimplePathBackdrop, asking);
    }

    /// `quads` with the solid fallback of each backdrop that falls back
    /// drawn beneath it, as every path that honours the transparency
    /// preference draws them.
    pub(crate) fn with_transparency_fallbacks<'q>(
        &self,
        quads: &'q [QuadInstance],
    ) -> std::borrow::Cow<'q, [QuadInstance]> {
        match self.resources.as_ref() {
            Some(resources) => with_fallbacks(
                quads,
                |id| resources.materials.get(id),
                self.state.backdrop_config,
                self.state.preferences,
            ),
            None => std::borrow::Cow::Borrowed(quads),
        }
    }

    /// The longest side a 2D texture can have on the compositor's device, in
    /// texels; unbounded before a device is attached, when nothing renders.
    pub(crate) fn max_texture_side(&self) -> u32 {
        self.state
            .stored_device
            .as_ref()
            .map_or(u32::MAX, |device| {
                crate::backend::allocate::max_texture_side(device)
            })
    }

    /// Records a render phase into the active [`FrameCaptureTracker`], if any.
    #[inline]
    pub(crate) fn record_capture_phase(
        &mut self,
        name: &'static str,
        draw_calls: u32,
        instances: u32,
        render_target_size: (u32, u32),
    ) {
        if draw_calls > 0
            && let Some(ref mut tracker) = self.frame_tracker
        {
            tracker.record_phase(name, draw_calls, instances, render_target_size);
        }
    }

    /// Counts an additional offscreen render target in the active
    /// [`FrameCaptureTracker`], if any.
    #[inline]
    pub(crate) fn add_capture_render_target(&mut self) {
        if let Some(ref mut tracker) = self.frame_tracker {
            tracker.add_render_target();
        }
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

    /// Enables spring-damped cursor smoothing for refractive glass effects.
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
    /// // Refractive glass: gentle trailing highlight
    /// compositor.enable_cursor_smoothing(Transition::GENTLE);
    ///
    /// // Underdamped: highlight "sloshes" past the pointer
    /// compositor.enable_cursor_smoothing(Transition::spring(Duration::from_millis(400), 0.4));
    /// ```
    pub fn enable_cursor_smoothing(&mut self, transition: crate::Transition) {
        self.state.cursor_smoothing =
            Some(crate::backend::cursors::SmoothedCursor::new(transition));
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

    /// Returns damage tracking and backdrop blur cache statistics from the most
    /// recent rendered frame.
    pub fn damage_stats(&self) -> crate::engine::DamageStats {
        self.state.scene_damage.stats()
    }

    /// Forces the next rendered frame to perform a full-viewport redraw and
    /// clears cached backdrop blurs.
    pub fn request_full_redraw(&mut self) {
        self.state.blur_cache.clear();
        self.state.scene_damage.request_full_redraw();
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

    /// How each edited text was drawn this frame, by the view holding it.
    #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
    pub(crate) fn edit_text_layouts(
        &self,
    ) -> &std::collections::HashMap<
        crate::a11y::PublishedNodeId,
        crate::a11y::text_layout::EditTextLayout,
    > {
        &self.state.edit_text_layouts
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
        self.state.scene_damage.resize(width, height);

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

        let render_targets = RenderTargetManager::new(device, width, height, surface_format)?;

        let materials = MaterialCache::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let gradients = crate::backend::gradients::GradientBuffer::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let polygons = crate::backend::polygon_buffer::PolygonBuffer::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        let styles = crate::backend::style_buffer::StyleBuffer::new(device)
            .map_err(|e| CompositorError::InitializationFailed(e.to_string()))?;

        // Create combined materials + gradients + polygons + styles bind group
        let materials_gradients_bind_group = sdf_pipeline.create_materials_gradients_bind_group(
            device,
            materials.gpu_buffer(),
            gradients.gpu_buffer(),
            gradients.stops_gpu_buffer(),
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
            )?)
        };

        self.resources = Some(CompositorResources {
            sdf_pipeline,
            blit_pipeline,
            render_targets,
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
            #[cfg(feature = "text")]
            vibrant_backdrop: None,
            sdf_mask_write: None,
            masked_blit: None,
            alpha_mask_targets: AlphaMaskTargets::new(surface_format),
            layer_filter_pool: None,
            isolation_scratch: None,
            isolation_sums: None,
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
            color_text_pipeline: None,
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
            color_glyph_atlas: None,
            #[cfg(feature = "text")]
            text_instance_buffer: None,
            #[cfg(feature = "text")]
            color_text_instance_buffer: None,
            #[cfg(feature = "text")]
            styled_text_instance_buffer: None,
            #[cfg(feature = "text")]
            glyph_styles: None,
            #[cfg(feature = "text")]
            vibrant_text_instance_buffer: None,
            #[cfg(feature = "text")]
            extra_text_instance_buffer: None,
            #[cfg(feature = "text")]
            rtt_text_instance_buffer: None,
            #[cfg(feature = "text")]
            rtt_styled_text_instance_buffer: None,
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
            // Feedback not enabled via initialize
            feedback_pipeline: None,
            feedback_texture_a: None,
            feedback_texture_b: None,
            feedback_view_a: None,
            feedback_view_b: None,
            color_matrix_pipeline: None,
            view_tree_targets: ViewTreeTargetPool::unbounded(surface_format),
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
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`](crate::OverDeviceLimit) when a side is longer than
    /// the device's largest texture; the compositor is then unchanged. A
    /// window that large renders at a size fitted to the device, the way
    /// [`Renderer::resize`](crate::Renderer::resize) does.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<(), crate::backend::OverDeviceLimit> {
        // Every frame target is this size or derived from it, so a size the
        // device holds is held before anything changes.
        crate::backend::allocate::check_texture_side(
            device,
            Some("Compositor frame"),
            width,
            height,
        )?;
        tracing::debug!(width, height, "Compositor resized");
        self.state.physical_size = (width, height);
        if let Some(ref mut resources) = self.resources {
            resources.render_targets.resize(device, width, height)?;
            // Resize the region blur pool for the new scene; a frame with a
            // larger capture scale re-fits it before capturing.
            if let Some(ref mut pool) = resources.region_blur_pool {
                let (blur_w, blur_h) = crate::compositor::region_blur_pool::slot_size_for(
                    (width, height),
                    self.state.backdrop_config.capture_scale,
                );
                pool.resize(device, blur_w, blur_h)?;
            }
            // The feedback trails start over at the new size: their pixels
            // were laid out for the old one.
            if width > 0
                && height > 0
                && let Some(format) = resources.feedback_texture_a.as_ref().map(|a| a.format())
            {
                resources.create_feedback_textures(device, width, height, format)?;
            }
        }
        // Blur pool textures changed — cached results are invalid
        self.state.blur_cache.clear();
        self.state.scene_damage.resize(width, height);
        // Content layer RTT textures are allocated at the old viewport size.
        // Rendering with new viewport_size uniform into old-sized textures
        // causes stretching. Drop them so fresh textures are allocated.
        self.content_layer_cache.clear();
        // Cached filtered layers were rasterised at the old size/format; drop them.
        self.layer_filter_cache.clear();
        // Clear bind group caches since texture views have changed
        self.clear_bind_group_caches();
        Ok(())
    }

    /// Enables or disables backdrop blur effects.
    pub fn set_backdrop_enabled(&mut self, enabled: bool) {
        if self.state.backdrop_enabled != enabled {
            self.state.backdrop_enabled = enabled;
            self.state.blur_cache.clear();
            self.state.scene_damage.request_full_redraw();
        }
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

    /// Ensures the persistent full-resolution scene target exists at `(width, height)`
    /// and the surface format, recreating it (and invalidating persistent scene
    /// damage state) when dimensions or format change.
    pub(crate) fn ensure_persistent_scene_target(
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
        let needs_recreate = match &resources.clipped_scene_target {
            Some(rt) => rt.width != width || rt.height != height || rt.format != format,
            None => true,
        };
        if needs_recreate {
            resources.clipped_scene_target =
                Some(crate::backend::render_targets::RenderTarget::new(
                    device,
                    width,
                    height,
                    format,
                    Some("Persistent Scene Target"),
                )?);
            self.state.scene_damage.invalidate_persistent_targets();
        }
        Ok(resources
            .clipped_scene_target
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
                        sdf_clip_rect: None,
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
        self.state.blur_cache.clear();
        self.state.scene_damage.request_full_redraw();
    }

    /// Returns the current backdrop configuration.
    pub fn backdrop_config(&self) -> &BackdropConfig {
        &self.state.backdrop_config
    }

    /// Sets the user's display preferences the compositor draws under. Under
    /// [`Reduce`](crate::TransparencyPreference::Reduce) transparency every
    /// backdrop region draws its solid fallback instead of a blur, as a
    /// region whose config asks for
    /// [`reduced_transparency`](BackdropConfig::reduced_transparency) does,
    /// in the grey of the colour scheme when its config names no colour
    /// ([`BackdropConfig::solid_fallback`]). A [`Renderer`](crate::Renderer)
    /// sets them from its [`preferences`](crate::Renderer::preferences); an
    /// app driving the compositor itself reads them with
    /// [`SystemPreferences::detect`](crate::SystemPreferences::detect).
    pub fn set_preferences(&mut self, preferences: crate::SystemPreferences) {
        self.state.preferences = preferences;
    }

    /// The display preferences the compositor draws under.
    pub fn preferences(&self) -> crate::SystemPreferences {
        self.state.preferences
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
        )?);

        if let Some(ref mut material_pipeline) = resources.material_pipeline {
            material_pipeline.set_max_regions(max_regions);
        }

        self.state.set_max_backdrop_regions(max_regions);
        // Pool recreated — cached blur results are invalid
        self.state.blur_cache.clear();
        self.state.scene_damage.request_full_redraw();
        Ok(())
    }

    /// Returns the number of backdrop regions this compositor can blur in one
    /// frame: what its material pipeline and blur pool hold once a frame has
    /// built them, and the budget they will be built with until then. `None`
    /// before the compositor is initialized.
    ///
    /// Regions past this count still render — they just skip the blur. See
    /// [`set_max_backdrop_regions`](Self::set_max_backdrop_regions).
    pub fn max_backdrop_regions(&self) -> Option<usize> {
        let resources = self.resources.as_ref()?;
        Some(if resources.material_pipeline.is_some() {
            resources.backdrop_region_capacity()
        } else {
            self.state.max_backdrop_regions
        })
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
    /// The first call builds the feedback pipeline and its buffers unless the
    /// compositor was built with them
    /// ([`CompositorBuilder::with_feedback`](crate::compositor::CompositorBuilder::with_feedback)).
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] before the compositor is
    /// initialized with a device, and what building the feedback buffers
    /// returns when they do not fit the device.
    pub fn enable_feedback(&mut self, config: FeedbackConfig) -> Result<(), CompositorError> {
        tracing::info!(?config, "Enabling feedback effects");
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
        self.ensure_pipeline(&device, &queue, Pipeline::Feedback)?;

        self.state.feedback_config = Some(config);
        self.state.feedback_needs_clear = true; // Clear on first frame
        self.state.scene_damage.request_full_redraw();
        Ok(())
    }

    /// Disables feedback effects.
    ///
    /// After calling this, no feedback pass will be rendered and the current
    /// frame will not be fed back to the next frame.
    pub fn disable_feedback(&mut self) {
        self.state.feedback_config = None;
        self.state.scene_damage.request_full_redraw();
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
    pub fn update_feedback(&mut self, config: FeedbackConfig) {
        if self.state.feedback_config.is_some() {
            self.state.feedback_config = Some(config);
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
    /// [`Quad::to_instance`](crate::Quad::to_instance) registers a quad's
    /// polygon itself, for as long as render calls draw it. Add one here to
    /// pin it: its ID stays valid in a hand-built [`QuadInstance::polygon_id`]
    /// until [`PolygonBuffer::unpin_all`](crate::PolygonBuffer::unpin_all).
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
    /// This path has no backdrop pass: a quad whose material blurs its
    /// backdrop draws its own fill alone, and the frame's
    /// [`FidelityReport`](crate::FidelityReport) counts it as
    /// [`Dropped::SimplePathBackdrop`](crate::Dropped::SimplePathBackdrop).
    /// [`render_with_auto_backdrop`](Self::render_with_auto_backdrop) draws it.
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
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
        time: f64,
        textures: Option<&crate::backend::textures::TextureManager>,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        let recorded =
            self.record_to_view(encoder, target, quads, clear_color, time, textures, cursor);
        self.end_render_call();
        recorded
    }

    /// [`render_to_view`](Self::render_to_view), short of ending the render call.
    // `textures` and `scale` feed the text passes, gated inside.
    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(not(feature = "text"), allow(unused_variables))]
    fn record_to_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
        time: f64,
        textures: Option<&crate::backend::textures::TextureManager>,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        let _span =
            tracing::trace_span!("Compositor::render_to_view", quads = quads.len()).entered();
        self.note_backdrops_without_a_pass(quads);
        let drawn = self.with_transparency_fallbacks(quads);
        let quads = drawn.as_ref();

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
        #[cfg(feature = "text")]
        let scale = self.state.scale_factor;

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
                resources.sync_tables(&device, &queue, false)?;
            }
        }

        // Prepare frame uniforms
        let frame_uniforms = self.frame_uniforms([width as f32, height as f32], time, cursor);
        let frame_bind_group = {
            let device = self
                .state
                .stored_device
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .create_frame_bind_group(device, &frame_uniforms, None)
        };

        // =========================================================================
        // Unified rendering: interleave quads and text by z-index (painter's algorithm)
        // =========================================================================
        {
            use crate::compositor::state::RenderBatch;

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

            let render_data = self.sort_frame_items(quads)?;

            // Upload ALL sorted quads to GPU buffer ONCE using the global z
            // range for consistent normalization between quads and text.
            if !render_data.sorted_quads.is_empty() {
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

            // Sync styles to GPU after quad upload populated them.
            {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                resources.sync_styles(&device, &queue)?;
            }

            // Every batch's glyphs are written before any pass is recorded:
            // buffer writes are immediate and passes deferred, so glyphs
            // written between passes would clobber the batch before them.
            #[cfg(feature = "text")]
            let text_ranges = crate::compositor::render::text_helpers::prepare_batch_text(
                &mut self.state,
                self.resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?,
                &device,
                &queue,
                &render_data,
                scale,
            )?;

            // =========================================================================
            // RENDER PASS: Interleave quad, text, and vibrant text batches in z-order
            // =========================================================================
            // The first written pass clears, and only when the caller asked for
            // a clear color at all: `None` draws over what the target holds.
            let mut first_batch = true;
            let first_clear = clear_color.is_some();

            #[cfg_attr(not(feature = "text"), allow(unused_variables))]
            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                #[cfg(feature = "text")]
                let ranges = text_ranges.get(&batch_idx).cloned().unwrap_or_default();
                match batch {
                    RenderBatch::Quads { start, count } => {
                        self.render_quad_batch_to_view(
                            encoder,
                            target,
                            *start,
                            *count,
                            wgpu_clear_color,
                            &frame_bind_group,
                            [width as f32, height as f32],
                            first_batch && first_clear,
                            textures,
                        )?;
                        first_batch = false;
                    }
                    #[cfg(feature = "text")]
                    RenderBatch::Text { .. } => {
                        if let Some((start, count)) = ranges.plain {
                            self.render_text_instance_range(
                                &device,
                                encoder,
                                target,
                                start,
                                count,
                                wgpu_clear_color,
                                first_batch && first_clear,
                                width,
                                height,
                                None,
                            )?;
                            first_batch = false;
                        }
                        if let Some((start, count)) = ranges.styled {
                            self.render_styled_text_instance_range(
                                &device,
                                encoder,
                                target,
                                start,
                                count,
                                GlyphSource::Frame,
                                wgpu_clear_color,
                                first_batch && first_clear,
                                width,
                                height,
                                None,
                            )?;
                            first_batch = false;
                        }
                        #[cfg(feature = "text-sdf")]
                        if let Some((start, count)) = ranges.sdf {
                            self.render_sdf_text_instance_range(
                                &device,
                                encoder,
                                target,
                                start,
                                count,
                                wgpu_clear_color,
                                first_batch && first_clear,
                                width,
                                height,
                                None,
                            )?;
                            first_batch = false;
                        }
                        if let Some((start, count)) = ranges.color {
                            self.render_color_text_instance_range(
                                &device,
                                encoder,
                                target,
                                start,
                                count,
                                wgpu_clear_color,
                                first_batch && first_clear,
                                width,
                                height,
                                None,
                            )?;
                            first_batch = false;
                        }
                    }
                    #[cfg(feature = "text")]
                    RenderBatch::VibrantText { config, .. } => {
                        if let Some((start, count)) = ranges.vibrant {
                            self.render_vibrant_text_instance_range(
                                &device,
                                &queue,
                                encoder,
                                target,
                                start,
                                count,
                                GlyphSource::Frame,
                                config,
                                (first_batch && first_clear).then_some(wgpu_clear_color),
                                width,
                                height,
                                [0.0, 0.0],
                                None,
                            )?;
                            first_batch = false;
                        }
                        if let Some((start, count)) = ranges.color {
                            self.render_color_text_instance_range(
                                &device,
                                encoder,
                                target,
                                start,
                                count,
                                wgpu_clear_color,
                                first_batch && first_clear,
                                width,
                                height,
                                None,
                            )?;
                            first_batch = false;
                        }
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

    /// Sorts `quads` (plus queued text and edit decoration quads when `text` is
    /// enabled) by z-index into interleaved render batches, and records the
    /// global z range for downstream text passes.
    pub(crate) fn sort_frame_items(
        &mut self,
        quads: &[QuadInstance],
    ) -> Result<crate::compositor::state::SortedRenderData, CompositorError> {
        use crate::compositor::state::SortedRenderData;

        #[cfg(feature = "text")]
        let render_data = {
            let all_text = std::mem::take(&mut self.state.queued_text);
            let scale = self.state.scale_factor;
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let decos = crate::compositor::render::text_helpers::generate_text_decoration_quads(
                &mut self.state,
                resources,
                &all_text,
                scale,
                true,
            );
            let merged_quads;
            let all_quads: &[QuadInstance] =
                if decos.under_text.is_empty() && decos.over_text.is_empty() {
                    quads
                } else {
                    merged_quads = quads
                        .iter()
                        .copied()
                        .chain(decos.under_text)
                        .chain(decos.over_text)
                        .collect::<Vec<_>>();
                    &merged_quads
                };
            let sdf_ready = self
                .resources
                .as_ref()
                .is_some_and(|r| r.has_sdf_text_support());
            SortedRenderData::from_items(all_quads, all_text, sdf_ready)
        };
        #[cfg(not(feature = "text"))]
        let render_data = SortedRenderData::from_quads(quads);

        self.state.current_min_z = Some(render_data.min_z);
        self.state.current_max_z = Some(render_data.max_z);
        Ok(render_data)
    }

    /// Clears `target` to `color` in a dedicated pass, for a frame that
    /// draws no batch to carry the clear.
    fn clear_view_background(
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        color: wgpu::Color,
    ) {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Background Clear"),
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
        frame_bind_group: &wgpu::BindGroup,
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
        render_pass.set_bind_group(2, frame_bind_group, &[]);
        render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

        crate::compositor::texture_batching::draw_textured_instances(
            &mut render_pass,
            &resources.background_buffer,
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
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        use crate::TextUniforms;

        if count == 0 {
            return Ok(());
        }
        let clamped_scissor = match scissor_rect {
            Some([x, y, w, h]) => match super::clamp_scissor_rect(x, y, w, h, width, height) {
                Some(sc) => Some(sc),
                None => return Ok(()),
            },
            None => None,
        };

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

        // Update uniforms
        let text_uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());
        let text_uniform_bind_group =
            text_pipeline.create_uniform_bind_group(device, &text_uniforms);

        let atlas_bind_group = text_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());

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

        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        text_instance_buffer.draw(&mut render_pass, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Renders a pre-uploaded range of RGBA color glyph instances from
    /// `color_text_instance_buffer`.
    #[cfg(feature = "text")]
    pub(crate) fn render_color_text_instance_range(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        clear_color: wgpu::Color,
        is_first: bool,
        width: u32,
        height: u32,
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        if count == 0 {
            return Ok(());
        }
        let clamped_scissor = match scissor_rect {
            Some([x, y, w, h]) => match super::clamp_scissor_rect(x, y, w, h, width, height) {
                Some(sc) => Some(sc),
                None => return Ok(()),
            },
            None => None,
        };

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let color_pipeline = resources
            .color_text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let color_atlas = resources
            .color_glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let Some(atlas_view) = color_atlas.texture_view() else {
            return Ok(());
        };
        let color_instance_buffer = resources
            .color_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let text_uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());
        let text_uniform_bind_group =
            color_pipeline.create_uniform_bind_group(device, &text_uniforms);
        let atlas_bind_group = color_pipeline.atlas_bind_group(device, atlas_view);

        let load_op = if is_first {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        #[cfg(feature = "gpu-profiler")]
        let query = self
            .gpu_timestamps
            .as_ref()
            .map(|ts| ts.begin_pass_query("color_text_instance_range", encoder));
        #[cfg(feature = "gpu-profiler")]
        let timestamp_writes = query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes());

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Color Text Instance Range Pass"),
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

        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(color_pipeline.pipeline());
        render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, color_pipeline.vertex_buffer().slice(..));
        color_instance_buffer.draw(&mut render_pass, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Renders a range of the frame's pre-uploaded scalable (SDF) text
    /// instances, as `render_text_instance_range` does the raster ones:
    /// clearing to `clear_color` first when `is_first`.
    #[cfg(feature = "text-sdf")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_sdf_text_instance_range(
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
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        if count == 0 {
            return Ok(());
        }
        let clamped_scissor = match scissor_rect {
            Some([x, y, w, h]) => match super::clamp_scissor_rect(x, y, w, h, width, height) {
                Some(sc) => Some(sc),
                None => return Ok(()),
            },
            None => None,
        };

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
        let sdf_generator = resources
            .sdf_generator
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let sdf_instance_buffer = resources
            .sdf_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let sdf_uniforms = crate::backend::pipelines::SdfTextUniforms::new(
            [width as f32, height as f32],
            [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
            sdf_generator.range(),
        )
        .with_blend_space(crate::backend::BlendSpace::of_format(
            resources.sdf_pipeline.surface_format(),
        ));
        let uniform_bind_group = sdf_text_pipeline.create_uniform_bind_group(device, &sdf_uniforms);
        let atlas_bind_group = sdf_text_pipeline.atlas_bind_group(device, sdf_atlas.texture_view());
        let style_bind_group = sdf_text_pipeline.create_style_bind_group(
            device,
            resources
                .glyph_styles
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?
                .gpu_buffer(),
        );

        let load_op = if is_first {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        #[cfg(feature = "gpu-profiler")]
        let query = self
            .gpu_timestamps
            .as_ref()
            .map(|ts| ts.begin_pass_query("sdf_text_instance_range", encoder));
        #[cfg(feature = "gpu-profiler")]
        let timestamp_writes = query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes());

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina SDF Text Instance Range Pass"),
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

        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(sdf_text_pipeline.pipeline());
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_bind_group(2, &style_bind_group, &[]);
        render_pass.set_vertex_buffer(0, sdf_text_pipeline.vertex_buffer().slice(..));
        sdf_instance_buffer.draw(&mut render_pass, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Renders a range of pre-uploaded styled text instances.
    ///
    /// Similar to `render_text_instance_range` but for styled text (with
    /// shadow/outline effects), through the StyledTextPipeline, reading the
    /// instances from the styled buffer `glyphs` names.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_styled_text_instance_range(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        glyphs: GlyphSource,
        clear_color: wgpu::Color,
        is_first: bool,
        width: u32,
        height: u32,
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        use crate::TextUniforms;

        if count == 0 {
            return Ok(());
        }
        let clamped_scissor = match scissor_rect {
            Some([x, y, w, h]) => match super::clamp_scissor_rect(x, y, w, h, width, height) {
                Some(sc) => Some(sc),
                None => return Ok(()),
            },
            None => None,
        };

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
        let styled_instance_buffer = match glyphs {
            GlyphSource::Frame => resources.styled_text_instance_buffer.as_ref(),
            GlyphSource::TransformedTree => resources.rtt_styled_text_instance_buffer.as_ref(),
        }
        .ok_or(CompositorError::TextNotEnabled)?;

        // Update uniforms
        let text_uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());
        let text_uniform_bind_group =
            styled_pipeline.create_uniform_bind_group(device, &text_uniforms);

        let atlas_bind_group = styled_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());
        let style_bind_group = styled_pipeline.create_style_bind_group(
            device,
            resources
                .glyph_styles
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?
                .gpu_buffer(),
        );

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

        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(styled_pipeline.pipeline());
        render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_bind_group(2, &style_bind_group, &[]);
        render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
        styled_instance_buffer.draw(&mut render_pass, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Readies a vibrant draw into `output`, `width × height`: the vibrant
    /// pipeline, created on first use, and the backdrop the text adapts to,
    /// `output` copied texel for texel to the vibrant backdrop's top-left, the
    /// backdrop grown to hold it first. Returns the share of the backdrop the
    /// copy covers, which the vibrant shader scales its screen UVs by.
    #[cfg(feature = "text")]
    pub(super) fn ready_vibrant_draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<[f32; 2], CompositorError> {
        use crate::backend::pipelines::BlitCopyParams;
        use crate::backend::render_targets::RenderTarget;

        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        resources.ensure_vibrant_text_pipeline(device, queue);
        // The blit pipeline draws in the scene target's format.
        let format = resources.render_targets.scene.format;
        let (held_width, held_height, held_format) = resources
            .vibrant_backdrop
            .as_ref()
            .map_or((0, 0, format), |held| {
                (held.width, held.height, held.format)
            });
        if width > held_width || height > held_height || held_format != format {
            resources.vibrant_backdrop = Some(RenderTarget::new(
                device,
                width.max(held_width),
                height.max(held_height),
                format,
                Some("Vibrant Text Backdrop"),
            )?);
        }
        let backdrop = resources
            .vibrant_backdrop
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        // Blit through the isolated method (avoids uniform buffer conflicts).
        resources.blit_pipeline.encode_copy_isolated(
            encoder,
            queue,
            device,
            &BlitCopyParams {
                source: output,
                target: &backdrop.view,
                source_rect: None,
                tint: [1.0, 1.0, 1.0, 1.0],
                scissor_rect: None,
                corner_radii: [0.0; 4],
                sdf_clip_rect: None,
                dest_rect: Some([0.0, 0.0, width as f32, height as f32]),
                clear: false,
                viewport_width: backdrop.width,
                viewport_height: backdrop.height,
            },
        );

        Ok([
            width as f32 / backdrop.width as f32,
            height as f32 / backdrop.height as f32,
        ])
    }

    /// Renders a range of pre-uploaded vibrant text instances.
    ///
    /// Vibrant text automatically adapts color based on backdrop luminance:
    /// what `target` holds beneath it, copied into the vibrant backdrop first
    /// ([`ready_vibrant_draw`](Self::ready_vibrant_draw)).
    ///
    /// # Arguments
    /// * `device` - GPU device for bind group creation
    /// * `queue` - Queue for the backdrop copy's uniforms
    /// * `encoder` - Command encoder for render commands
    /// * `target` - Output texture view
    /// * `start` - Start index in vibrant instance buffer
    /// * `count` - Number of instances to render
    /// * `glyphs` - Which buffer holds those instances
    /// * `config` - Vibrant text configuration (colors, thresholds)
    /// * `clear` - The colour to clear `target` to first, when this is the
    ///   first pass to draw into it: the text adapts to that colour, so the
    ///   clear comes before the backdrop copy
    /// * `width` - Target width in pixels
    /// * `height` - Target height in pixels
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_vibrant_text_instance_range(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        glyphs: GlyphSource,
        config: &crate::api::text_content::VibrantTextConfig,
        clear: Option<wgpu::Color>,
        width: u32,
        height: u32,
        viewport_offset: [f32; 2],
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        use crate::backend::pipelines::VibrantTextUniforms;

        if count == 0 {
            return Ok(());
        }
        let clamped_scissor = match scissor_rect {
            Some([x, y, w, h]) => match super::clamp_scissor_rect(x, y, w, h, width, height) {
                Some(sc) => Some(sc),
                None => return Ok(()),
            },
            None => None,
        };
        if let Some(color) = clear {
            self.clear_target(encoder, target, color)?;
        }
        let backdrop_scale =
            self.ready_vibrant_draw(device, queue, encoder, target, width, height)?;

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
        let vibrant_instance_buffer = match glyphs {
            GlyphSource::Frame => resources.vibrant_text_instance_buffer.as_ref(),
            GlyphSource::TransformedTree => resources.rtt_text_instance_buffer.as_ref(),
        }
        .ok_or(CompositorError::TextNotEnabled)?;
        let backdrop_view = &resources
            .vibrant_backdrop
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?
            .view;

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
        let vibrant_uniform_bind_group =
            vibrant_pipeline.create_uniform_bind_group(device, &uniforms);

        // Create bind groups for atlas and backdrop
        let atlas_bind_group =
            vibrant_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());

        let backdrop_bind_group = vibrant_pipeline.backdrop_bind_group(device, backdrop_view);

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

        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(vibrant_pipeline.pipeline());
        render_pass.set_bind_group(0, &vibrant_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_bind_group(2, &backdrop_bind_group, &[]);
        render_pass.set_vertex_buffer(0, vibrant_pipeline.vertex_buffer_slice());
        vibrant_instance_buffer.draw(&mut render_pass, start..start + count);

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

    /// Texels the layer-filter cache holds; its memory is this many texels of
    /// the render format.
    pub fn layer_filter_cache_texels(&self) -> u64 {
        self.layer_filter_cache.texels()
    }

    /// Texels the layer-filter cache may hold: [`CACHED_LAYER_SCREENS`] of the
    /// window.
    pub(super) fn layer_cache_budget(&self) -> u64 {
        CACHED_LAYER_SCREENS * self.screen_texels()
    }

    /// Texels in the window: the unit layer memory is budgeted in, since it
    /// tracks both the device and how much filtered content can show.
    pub(super) fn screen_texels(&self) -> u64 {
        let (width, height) = self.state.physical_size;
        u64::from(width) * u64::from(height)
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
        time: f64,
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

        self.render_to_view(&mut encoder, target, quads, clear_color, time, None, None)?;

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

    /// Starts building a queued rich text run from a [`RichText`](crate::RichText).
    ///
    /// Flattens the rich text's spans into byte-range [`StyledSpan`](crate::StyledSpan)s
    /// on the returned [`TextBuilder`]. Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn rich_text(&mut self, rich: &crate::api::RichText) -> TextBuilder<'_> {
        let (text, spans) = rich.to_text_and_spans();
        TextBuilder::new(self, text).spans(spans)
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
        self.queue_layer_text(text_items, None);
    }

    /// Queues the text of one laid-out tree, as
    /// [`queue_positioned_text`](Self::queue_positioned_text) does, where
    /// `layer` is the overlay layer that tree is (`None` for the main tree).
    ///
    /// The layer is how an edited text's layout is filed for the
    /// accessibility tree, which scopes keys per tree as views do
    /// ([`PublishedNodeId`](crate::a11y::PublishedNodeId)). Requires the `text`
    /// feature.
    #[cfg(feature = "text")]
    pub fn queue_layer_text(&mut self, text_items: Vec<PositionedText>, layer: Option<&str>) {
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
                spans: item.spans,
                position: [item.x, item.y],
                z_index: item.z_index,
                font_size: item.font_size,
                line_height: item.line_height,
                color: Color::linear(item.color[0], item.color[1], item.color[2], item.color[3]),
                paper: item.paper.map(|[r, g, b]| Color::linear_rgb(r, g, b)),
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
                rotation: item.rotation,
                overflow: item.overflow,
                scroll_container_key: item.scroll_container_key,
                filter_layer: item.filter_layer,
                isolated_layer: item.isolated_layer,
                screen_layer: item.screen_layer,
                edit_text_id: item
                    .edit_info
                    .as_ref()
                    .and(item.view_key.as_deref())
                    .map(|key| crate::a11y::PublishedNodeId::for_key(layer, key)),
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
        self.state.scene_damage.request_full_redraw();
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

    /// Returns a mutable reference to the internal RGBA color glyph atlas.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn color_glyph_atlas_mut(&mut self) -> Option<&mut crate::text::ColorGlyphAtlas> {
        self.resources
            .as_mut()
            .and_then(|r| r.color_glyph_atlas.as_mut())
    }

    /// Returns a reference to the internal RGBA color glyph atlas.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn color_glyph_atlas(&self) -> Option<&crate::text::ColorGlyphAtlas> {
        self.resources
            .as_ref()
            .and_then(|r| r.color_glyph_atlas.as_ref())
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
        self.ensure_pipeline(device, queue, Pipeline::Text)?;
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
        let text_uniform_bind_group = text_pipeline.create_uniform_bind_group(device, &uniforms);

        // The caller's buffer holds what fits; the rest is reported.
        let fits = (instance_buffer.size() / std::mem::size_of::<TextInstance>() as u64) as usize;
        let scaled = self.state.scaled_text(instances);
        let count = scaled.len().min(fits);
        queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&scaled[..count]));
        if count < instances.len() {
            self.state
                .fidelity
                .note_dropped(super::Dropped::TextInstance, instances.len() - count);
        }

        // Ensure atlas bind group is cached (returns key for lookup)
        let atlas_bind_group = text_pipeline.atlas_bind_group(device, atlas_view);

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
        render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
        // Borrow cache for reading during render pass
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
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

        let width = self.state.width();
        let height = self.state.height();
        let uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());

        let scaled = self.state.scaled_text(instances);
        let count = scaled.len() as u32;
        self.resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?
            .extra_text_instance_buffer
            .as_mut()
            .ok_or(CompositorError::TextNotEnabled)?
            .upload(device, queue, scaled);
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
            .extra_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let text_uniform_bind_group = text_pipeline.create_uniform_bind_group(device, &uniforms);

        // Ensure atlas bind group is cached
        let atlas_bind_group = text_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());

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
        render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        instance_buffer.draw(&mut render_pass, 0..count);

        Ok(())
    }

    /// Ends a render call once it has recorded its draws: the glyphs it drew,
    /// the runs it shaped and the polygon rows it drew stay, and what it did
    /// not use may be evicted from the next call on.
    ///
    /// Every caller submits a render call's encoder before the next compositor
    /// entry prepares text or polygons — the contract the frame's style epoch
    /// already rests on ([`prepare_frame_styles`](Self::prepare_frame_styles))
    /// — so no later insert can overwrite texels or rows ahead of the draws
    /// that read them. Work done before the render call (a transformed tree's
    /// prep pass, a caller's own instances, layout) belongs to the same call.
    /// The style table still holds the call's appearances here (the next
    /// epoch clears it), so its polygon IDs are the rows the call drew,
    /// instances a caller converted in an earlier frame included.
    pub(crate) fn end_render_call(&mut self) {
        let Some(resources) = self.resources.as_mut() else {
            return;
        };
        resources
            .polygons
            .end_render_call(resources.styles.polygon_ids());
        resources
            .materials
            .end_render_call(resources.styles.material_ids());
        // After the materials: a gradient lives while a live material reads it.
        resources
            .gradients
            .end_render_call(resources.materials.gradient_ids());
        let dropped = resources.styles.take_dropped();
        self.state
            .fidelity
            .note_dropped(super::Dropped::TableFull, dropped);
        #[cfg(feature = "text")]
        if let Some(glyph_styles) = resources.glyph_styles.as_mut() {
            self.state
                .fidelity
                .note_dropped(super::Dropped::TableFull, glyph_styles.take_dropped());
        }
        #[cfg(feature = "text")]
        {
            if let Some(atlas) = resources.glyph_atlas.as_mut() {
                atlas.end_frame();
            }
            if let Some(atlas) = resources.color_glyph_atlas.as_mut() {
                atlas.end_frame();
            }
            if let Some(text_renderer) = resources.text_renderer.as_mut() {
                text_renderer.end_frame();
            }
            #[cfg(feature = "text-sdf")]
            if let Some(atlas) = resources.sdf_atlas.as_mut() {
                atlas.end_frame();
            }
        }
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
            if let Some(color_text) = &mut resources.color_text_pipeline {
                color_text.clear_bind_group_cache();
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

    /// Begins the clipped path's frame: the style registry's epoch, then the
    /// instance buffers' write tracking and append cursors.
    ///
    /// Buffer writes are immediate while render passes are deferred, so an
    /// RTT prep pass (a transformed tree's `render_quads_and_text_to_texture`)
    /// that records draws referencing style slots must not have those slots
    /// re-assigned by the terminal render call's own registration. The
    /// registry clears only if no prep pass began the epoch already; the
    /// caller then closes the frame by clearing the flag. Materials, like
    /// polygons, live while render calls draw them (`end_render_call`).
    ///
    /// The buffers' frame begins regardless, as the auto-backdrop path's
    /// terminal call begins it: prep passes write only the RTT buffers, which
    /// nothing writes after them, so resetting their cursors here readies the
    /// next frame without clobbering this one — and skipping it would carry one
    /// frame's write log and cursors into the next.
    ///
    /// Clearing styles each frame also keeps the dedup map from growing
    /// unbounded: without it, each new `InstanceStyle` (e.g. when material
    /// IDs shift between frames) would append forever.
    pub(super) fn prepare_frame_resources(&mut self) {
        let began_epoch = std::mem::replace(&mut self.state.frame_resources_prepared, true);
        if let Some(resources) = self.resources.as_mut() {
            if !began_epoch {
                resources.styles.clear();
                #[cfg(feature = "text")]
                if let Some(glyph_styles) = resources.glyph_styles.as_mut() {
                    glyph_styles.begin_frame();
                }
                #[cfg(feature = "text")]
                if let Some(glyph_styles) = resources.glyph_styles.as_mut() {
                    glyph_styles.begin_frame();
                }
            }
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
    pub(crate) fn prepare_frame_styles(&mut self) {
        if self.state.frame_resources_prepared {
            return;
        }
        self.state.frame_resources_prepared = true;
        if let Some(resources) = self.resources.as_mut() {
            resources.styles.clear();
            #[cfg(feature = "text")]
            if let Some(glyph_styles) = resources.glyph_styles.as_mut() {
                glyph_styles.begin_frame();
            }
        }
    }

    /// Resets the ViewTree target pool for the next frame.
    ///
    /// Call at the end of each frame to return all acquired targets to the pool.
    /// This must be called after all rendering is complete but before starting
    /// the next frame. Released images wait for reuse up to the frame's image
    /// budget, so the next frame's trees find theirs.
    pub fn reset_view_tree_targets(&mut self) {
        let idle = crate::compositor::resources::IdleLimit::Texels(self.transformed_tree_budget());
        if let Some(resources) = self.resources.as_mut() {
            let pool = &mut resources.view_tree_targets;
            pool.set_idle_limit(idle);
            pool.end_frame();
        }
    }
}

#[cfg(test)]
#[path = "compositor_tests.rs"]
mod compositor_tests;
