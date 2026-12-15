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
        #[cfg(feature = "text")] prebuilt_text_renderer: Option<TextRenderer>,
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
            struct StartupBundle {
                sdf_pipeline: SdfPipeline,
                blit_pipeline: BlitPipeline,
                blur_pipeline: Option<BlurPipeline>,
                kawase_pipeline: Option<KawasePipeline>,
                dual_filter_pipeline: Option<DualFilterPipeline>,
                material_pipeline: Option<MaterialPipeline>,
                text_pipeline: Option<TextPipeline>,
                color_text_pipeline: Option<ColorTextPipeline>,
                styled_text_pipeline: Option<StyledTextPipeline>,
                vibrant_text_pipeline: Option<VibrantTextPipeline>,
                #[cfg(feature = "text")]
                text_renderer: Option<TextRenderer>,
            }

            let need_text_pipeline =
                (cfg!(feature = "text") && enable_text) || set.contains(Pipeline::Text);
            let need_styled_text =
                (cfg!(feature = "text") && enable_text) || set.contains(Pipeline::StyledText);
            let regions = max_backdrop_regions.unwrap_or(DEFAULT_MAX_REGIONS);

            // Compile startup pipelines (and system font scan when not already
            // prebuilt) concurrently on native: SdfPipeline dominates both warm
            // and cold compilation, so overlapping Blit/Text/StyledText/fonts
            // behind it hides them from startup latency.
            #[cfg(not(target_arch = "wasm32"))]
            let startup = {
                let device_ref = device.as_ref();
                let queue_ref = queue.as_ref();
                let set_ref = &set;
                #[cfg(feature = "text")]
                let mut prebuilt = prebuilt_text_renderer;

                std::thread::scope(|scope| -> Result<StartupBundle, CompositorError> {
                    let join_err = |_| {
                        CompositorError::InitializationFailed(
                            "startup pipeline thread panicked".into(),
                        )
                    };

                    let blit_handle =
                        scope.spawn(move || BlitPipeline::new(device_ref, surface_format));

                    let text_handle = scope.spawn(move || {
                        let tp = need_text_pipeline
                            .then(|| TextPipeline::new(device_ref, queue_ref, surface_format));
                        let stp = need_styled_text.then(|| {
                            StyledTextPipeline::new(device_ref, queue_ref, surface_format)
                        });
                        let ctp = set_ref
                            .contains(Pipeline::ColorText)
                            .then(|| ColorTextPipeline::new(device_ref, queue_ref, surface_format));
                        let vtp = set_ref.contains(Pipeline::VibrantText).then(|| {
                            let pipeline = VibrantTextPipeline::new(device_ref, surface_format);
                            pipeline.init_vertex_buffer(queue_ref);
                            pipeline
                        });
                        (tp, stp, ctp, vtp)
                    });

                    let effects_handle = scope.spawn(move || {
                        let blur = set_ref
                            .contains(Pipeline::Blur)
                            .then(|| BlurPipeline::new(device_ref, surface_format));
                        let kawase = set_ref
                            .contains(Pipeline::Kawase)
                            .then(|| KawasePipeline::new(device_ref, surface_format));
                        let dual = set_ref
                            .contains(Pipeline::DualFilter)
                            .then(|| DualFilterPipeline::new(device_ref, surface_format));
                        let mat = set_ref.contains(Pipeline::Material).then(|| {
                            MaterialPipeline::new(device_ref, queue_ref, surface_format, regions)
                        });
                        (blur, kawase, dual, mat)
                    });

                    #[cfg(feature = "text")]
                    let font_handle = if enable_text && prebuilt.is_none() {
                        Some(scope.spawn(move || {
                            if bundled_fonts_only {
                                TextRenderer::new_bundled_with_locale(text_locale)
                            } else {
                                TextRenderer::new_with_locale(text_locale)
                            }
                        }))
                    } else {
                        None
                    };

                    // SdfPipeline is the longest pole; run it on the calling thread.
                    let sdf_pipeline = SdfPipeline::new(device_ref, queue_ref, surface_format);

                    let blit_pipeline = blit_handle.join().map_err(join_err)?;
                    let (
                        text_pipeline,
                        styled_text_pipeline,
                        color_text_pipeline,
                        vibrant_text_pipeline,
                    ) = text_handle.join().map_err(join_err)?;
                    let (blur_pipeline, kawase_pipeline, dual_filter_pipeline, material_pipeline) =
                        effects_handle.join().map_err(join_err)?;
                    #[cfg(feature = "text")]
                    let text_renderer = match font_handle {
                        Some(h) => Some(h.join().map_err(join_err)?),
                        None => prebuilt.take(),
                    };

                    Ok(StartupBundle {
                        sdf_pipeline,
                        blit_pipeline,
                        blur_pipeline,
                        kawase_pipeline,
                        dual_filter_pipeline,
                        material_pipeline,
                        text_pipeline,
                        color_text_pipeline,
                        styled_text_pipeline,
                        vibrant_text_pipeline,
                        #[cfg(feature = "text")]
                        text_renderer,
                    })
                })?
            };

            #[cfg(target_arch = "wasm32")]
            let startup = StartupBundle {
                sdf_pipeline: SdfPipeline::new(&device, &queue, surface_format),
                blit_pipeline: BlitPipeline::new(&device, surface_format),
                blur_pipeline: set
                    .contains(Pipeline::Blur)
                    .then(|| BlurPipeline::new(&device, surface_format)),
                kawase_pipeline: set
                    .contains(Pipeline::Kawase)
                    .then(|| KawasePipeline::new(&device, surface_format)),
                dual_filter_pipeline: set
                    .contains(Pipeline::DualFilter)
                    .then(|| DualFilterPipeline::new(&device, surface_format)),
                material_pipeline: set
                    .contains(Pipeline::Material)
                    .then(|| MaterialPipeline::new(&device, &queue, surface_format, regions)),
                text_pipeline: need_text_pipeline
                    .then(|| TextPipeline::new(&device, &queue, surface_format)),
                color_text_pipeline: set
                    .contains(Pipeline::ColorText)
                    .then(|| ColorTextPipeline::new(&device, &queue, surface_format)),
                styled_text_pipeline: need_styled_text
                    .then(|| StyledTextPipeline::new(&device, &queue, surface_format)),
                vibrant_text_pipeline: set.contains(Pipeline::VibrantText).then(|| {
                    let pipeline = VibrantTextPipeline::new(&device, surface_format);
                    pipeline.init_vertex_buffer(&queue);
                    pipeline
                }),
                #[cfg(feature = "text")]
                text_renderer: if enable_text {
                    Some(prebuilt_text_renderer.unwrap_or_else(|| {
                        if bundled_fonts_only {
                            TextRenderer::new_bundled_with_locale(text_locale)
                        } else {
                            TextRenderer::new_with_locale(text_locale)
                        }
                    }))
                } else {
                    None
                },
            };

            let StartupBundle {
                sdf_pipeline,
                blit_pipeline,
                blur_pipeline,
                kawase_pipeline,
                dual_filter_pipeline,
                material_pipeline,
                text_pipeline,
                color_text_pipeline,
                styled_text_pipeline,
                vibrant_text_pipeline,
                #[cfg(feature = "text")]
                    text_renderer: prewarmed_text_renderer,
            } = startup;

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
            ) = if let Some(mut tr) = prewarmed_text_renderer {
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
                glyph_contrast: crate::text::GlyphContrast::default(),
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
                glyph_contrast: self.state.glyph_contrast,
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
            glyph_contrast: crate::text::GlyphContrast::default(),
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

    /// Sets the platform contrast curve applied to monochrome glyph coverage
    /// (see [`GlyphContrast`](crate::text::GlyphContrast)). Takes effect on
    /// the next frame.
    #[cfg(feature = "text")]
    pub fn set_glyph_contrast(&mut self, contrast: crate::text::GlyphContrast) {
        self.state.glyph_contrast = contrast;
        self.state.blur_cache.clear();
        self.state.scene_damage.request_full_redraw();
        if let Some(ref mut resources) = self.resources {
            resources.glyph_contrast = contrast;
        }
    }

    /// The platform contrast curve applied to monochrome glyph coverage (see
    /// [`set_glyph_contrast`](Self::set_glyph_contrast)).
    #[cfg(feature = "text")]
    pub fn glyph_contrast(&self) -> crate::text::GlyphContrast {
        self.state.glyph_contrast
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

    /// Returns the logical window-space `(start, end)` edge rectangles of the
    /// active text selection rendered this frame, or `None` when nothing has a
    /// non-empty selection (or the `text` feature is off).
    pub fn ime_selection_rects(&self) -> Option<(crate::layout::Rect, crate::layout::Rect)> {
        #[cfg(feature = "text")]
        {
            self.state.ime_selection_rects
        }
        #[cfg(not(feature = "text"))]
        {
            None
        }
    }

    /// Returns the logical window-space `(start, end)` selection edge
    /// rectangles for the keyed text view rendered this frame, or `None` when
    /// `key` has no non-empty selection (or the `text` feature is off).
    pub fn text_selection_endpoints(
        &self,
        key: &str,
    ) -> Option<(crate::layout::Rect, crate::layout::Rect)> {
        #[cfg(feature = "text")]
        {
            self.state.text_selection_endpoints.get(key).copied()
        }
        #[cfg(not(feature = "text"))]
        {
            let _ = key;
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
}

mod config_and_feedback;
mod render_api;
mod text_api;

#[cfg(test)]
#[path = "compositor_tests.rs"]
mod compositor_tests;
