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
use crate::compositor::region_blur_pool::DEFAULT_MAX_REGIONS;
#[cfg(feature = "text")]
use crate::compositor::resources::InstanceBuffer;
use crate::compositor::resources::{CompositorResources, TextResources};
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

/// Screens of texels of recently unmounted cached scroll-container RTTs that
/// `ContentLayerCache` retains in its grace LRU so workspace/tab switches back
/// to a prior panel reuse warm textures without GPU reallocation or full
/// Phase 0b redraws. Three screens holds one full-viewport `2×`-overscanned
/// container (`DEFAULT_OVERSCAN_FACTOR = 0.5`) including 64 px bucket rounding.
pub(super) const IDLE_SCROLL_CACHE_SCREENS: u64 = 3;

/// Frames an unmounted cached scroll-container RTT may stay in the grace LRU
/// before aging out even when below [`IDLE_SCROLL_CACHE_SCREENS`].
pub(super) const IDLE_SCROLL_CACHE_FRAMES: u64 = 300;

/// Consecutive frames with no backdrop-blur regions after which the lazily
/// allocated `RegionBlurPool` releases its GPU texture arrays back to the OS.
/// Matches [`IDLE_SCROLL_CACHE_FRAMES`] (~2.5 s at 120 Hz / 5 s at 60 Hz).
pub(super) const IDLE_BLUR_POOL_FRAMES: u64 = 300;

/// Consecutive frames without vibrant text or clip-shape stencil masks after
/// which their lazily allocated auxiliary full-viewport GPU targets
/// (`vibrant_backdrop` and `clip_stencil_buffer`) release back to the OS.
/// Matches [`IDLE_BLUR_POOL_FRAMES`] (~2.5 s at 120 Hz / 5 s at 60 Hz).
pub(super) const IDLE_AUX_TARGET_FRAMES: u64 = 300;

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
    /// Scroll container RTT textures drained on viewport resize and recycled on
    /// the next frame if their bucketed dimensions still match, eliminating
    /// per-frame GPU texture allocations during interactive resize drags.
    pub(crate) recycled_scroll_targets: Vec<std::sync::Arc<super::resources::ViewTreeTarget>>,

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
    /// falls back to CPU-side timing.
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

    /// Whether the current render call used `RegionBlurPool`.
    blur_pool_used_this_frame: bool,
    /// Consecutive render calls with no backdrop blur while `RegionBlurPool` is allocated.
    blur_pool_idle_frames: u64,
    /// Whether the current render call used `text.vibrant_backdrop`.
    #[cfg(feature = "text")]
    vibrant_backdrop_used_this_frame: bool,
    /// Consecutive render calls without vibrant text while `vibrant_backdrop` is allocated.
    #[cfg(feature = "text")]
    vibrant_backdrop_idle_frames: u64,
    /// Whether the current render call used `clip_stencil_buffer`.
    clip_stencil_used_this_frame: bool,
    /// Consecutive render calls without clip-shape stencils while `clip_stencil_buffer` is allocated.
    clip_stencil_idle_frames: u64,

    /// Post-frame-1 background pipeline warmup receiver (native only).
    /// Eliminates first-interaction shader compilation stalls without delaying cold start.
    #[cfg(not(target_arch = "wasm32"))]
    background_warmup: BackgroundWarmup,
}

#[cfg(not(target_arch = "wasm32"))]
enum BackgroundWarmup {
    Idle,
    Running(std::sync::mpsc::Receiver<WarmedPipeline>),
    Done,
}

#[cfg(not(target_arch = "wasm32"))]
enum WarmedPipeline {
    SdfMaskWrite(crate::backend::pipelines::SdfMaskWritePipeline),
    MaskedBlit(crate::backend::pipelines::MaskedBlitPipeline),
    SdfStencilWrite(crate::backend::pipelines::SdfStencilPipeline),
    SdfStencilTest(crate::backend::pipelines::SdfStencilPipeline),
    Kawase(KawasePipeline),
    DualFilter(DualFilterPipeline),
    Material(Box<MaterialPipeline>),
    Blur(BlurPipeline),
    ColorMatrix(ColorMatrixPipeline),
    LayerFilterColor(ColorMatrixPipeline),
    DropShadow(crate::backend::pipelines::DropShadowPipeline),
    MipPyramid(crate::backend::pipelines::MipPyramidPipeline),
    ColorText(ColorTextPipeline),
}

/// Lightweight render statistics collected each frame.
///
/// Updated by render methods, read by the profiler for [`FrameProfile`](crate::compositor::profiler::FrameProfile).
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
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
            recycled_scroll_targets: Vec::new(),
            screen_snapshots: super::screen_snapshot::ScreenSnapshotCache::new(),
            layer_filter_cache: super::layer_filter_cache::LayerFilterCache::new(),
            gpu_timestamps: None,
            last_render_stats: RenderStats::default(),
            frame_tracker: None,
            #[cfg(feature = "profiler")]
            profiler: super::profiler::Profiler::new(),
            blur_pool_used_this_frame: false,
            blur_pool_idle_frames: 0,
            #[cfg(feature = "text")]
            vibrant_backdrop_used_this_frame: false,
            #[cfg(feature = "text")]
            vibrant_backdrop_idle_frames: 0,
            clip_stencil_used_this_frame: false,
            clip_stencil_idle_frames: 0,
            #[cfg(not(target_arch = "wasm32"))]
            background_warmup: BackgroundWarmup::Idle,
        }
    }

    /// Marks the blur pool as active in the current render call so it is not
    /// aged out at [`end_render_call`](Self::end_render_call).
    pub(crate) fn note_blur_pool_used(&mut self) {
        self.blur_pool_used_this_frame = true;
        self.blur_pool_idle_frames = 0;
    }

    /// Releases the lazily allocated `RegionBlurPool` after
    /// [`IDLE_BLUR_POOL_FRAMES`] consecutive render calls with no backdrop
    /// blur, reclaiming its GPU texture arrays while keeping rapid modal
    /// open/close transitions warm.
    pub(crate) fn tick_idle_blur_pool(&mut self) {
        if std::mem::take(&mut self.blur_pool_used_this_frame) {
            return;
        }
        let Some(resources) = self.resources.as_mut() else {
            return;
        };
        if resources.region_blur_pool.is_none() {
            self.blur_pool_idle_frames = 0;
            return;
        }
        self.blur_pool_idle_frames += 1;
        if self.blur_pool_idle_frames > IDLE_BLUR_POOL_FRAMES {
            resources.region_blur_pool = None;
            resources.clear_blur_bind_group_caches();
            self.state.blur_cache.clear();
            self.blur_pool_idle_frames = 0;
        }
    }

    /// Marks `text.vibrant_backdrop` as active in the current render call so it
    /// is not aged out at [`end_render_call`](Self::end_render_call).
    #[cfg(feature = "text")]
    pub(crate) fn note_vibrant_backdrop_used(&mut self) {
        self.vibrant_backdrop_used_this_frame = true;
        self.vibrant_backdrop_idle_frames = 0;
    }

    /// Marks `clip_stencil_buffer` as active in the current render call so it
    /// is not aged out at [`end_render_call`](Self::end_render_call).
    pub(crate) fn note_clip_stencil_used(&mut self) {
        self.clip_stencil_used_this_frame = true;
        self.clip_stencil_idle_frames = 0;
    }

    /// Releases lazily allocated full-viewport auxiliary GPU targets
    /// (`text.vibrant_backdrop`, `clip_stencil_buffer`) after
    /// [`IDLE_AUX_TARGET_FRAMES`] consecutive render calls that did not use
    /// them, reclaiming their VRAM when the effect leaves the screen.
    pub(crate) fn tick_idle_aux_targets(&mut self) {
        let Some(resources) = self.resources.as_mut() else {
            return;
        };

        #[cfg(feature = "text")]
        if !std::mem::take(&mut self.vibrant_backdrop_used_this_frame) {
            if resources.text.vibrant_backdrop.is_some() {
                self.vibrant_backdrop_idle_frames += 1;
                if self.vibrant_backdrop_idle_frames > IDLE_AUX_TARGET_FRAMES {
                    resources.text.vibrant_backdrop = None;
                    if let Some(ref p) = resources.vibrant_text_pipeline {
                        p.clear_bind_group_cache();
                    }
                    self.vibrant_backdrop_idle_frames = 0;
                }
            } else {
                self.vibrant_backdrop_idle_frames = 0;
            }
        }

        if !std::mem::take(&mut self.clip_stencil_used_this_frame) {
            if resources.clip_stencil_buffer.is_some() {
                self.clip_stencil_idle_frames += 1;
                if self.clip_stencil_idle_frames > IDLE_AUX_TARGET_FRAMES {
                    resources.clip_stencil_buffer = None;
                    self.clip_stencil_idle_frames = 0;
                }
            } else {
                self.clip_stencil_idle_frames = 0;
            }
        }

        resources.blend_backdrop.tick_idle(IDLE_AUX_TARGET_FRAMES);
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
        glyph_atlas_max_pages: u32,
        color_glyph_atlas_size: u32,
        color_glyph_atlas_max_size: u32,
        color_glyph_atlas_max_pages: u32,
        sdf_atlas_max_size: u32,
        sdf_atlas_max_pages: u32,
        enable_feedback: bool,
        shared: Option<super::SharedGpuResources>,
        #[cfg(feature = "text")] prebuilt_text_renderer: Option<TextRenderer>,
    ) -> Result<Self, CompositorError> {
        if let Some(ref shared) = shared
            && shared.surface_format() != surface_format
        {
            return Err(CompositorError::IncompatibleSharedFormat {
                shared: shared.surface_format(),
                requested: surface_format,
            });
        }

        let mut state =
            CompositorState::with_capacity(width, height, scale_factor, buffer_capacity);
        state.surface_format = Some(surface_format);
        state.stored_device = Some(device.clone());
        state.stored_queue = Some(queue.clone());
        // Store configured max_backdrop_regions for lazy pool initialization
        if let Some(regions) = max_backdrop_regions {
            state.set_max_backdrop_regions(regions);
        }

        // Build resources if shared resources or a prewarm set is provided
        let resources = if let Some(shared) = shared {
            let set = prewarm_set.unwrap_or_else(PipelineSet::minimal);
            let sliced = shared.share_pipelines(&device, &queue, Some(set.clone()), enable_text);
            let regions = max_backdrop_regions.unwrap_or(DEFAULT_MAX_REGIONS);

            let mut resources = CompositorResources::new_core_with_pipelines(
                &device,
                sliced.sdf,
                sliced.blit,
                width,
                height,
                surface_format,
                buffer_capacity,
                state.solid_region_capacity,
                TextResources::from_state(&state.text),
            )?;
            resources.blur_pipeline = sliced.blur;
            resources.kawase_pipeline = sliced.kawase;
            resources.dual_filter_pipeline = sliced.dual_filter;
            resources.material_pipeline = set
                .contains(Pipeline::Material)
                .then(|| MaterialPipeline::new(&device, &queue, surface_format, regions));
            resources.text_pipeline = sliced.text;
            resources.color_text_pipeline = sliced.color_text;
            resources.styled_text_pipeline = sliced.styled_text;
            resources.vibrant_text_pipeline = sliced.vibrant_text;
            resources.color_matrix_pipeline = sliced.color_matrix;

            #[cfg(feature = "text")]
            if enable_text {
                let text_slice = shared.share_text(scale_factor, bundled_fonts_only, text_locale);
                resources.text.text_renderer = Some(text_slice.text_renderer);
                resources.text.shared_resources = Some(shared.clone());
                resources.text.synced_font_epoch = text_slice.synced_font_epoch;
                resources.text.glyph_atlas =
                    Some(super::resources::AtlasSlot::Shared(text_slice.glyph_atlas));
                resources.text.color_glyph_atlas = Some(super::resources::AtlasSlot::Shared(
                    text_slice.color_glyph_atlas,
                ));
                resources.text.text_instance_buffer = Some(InstanceBuffer::<TextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina Text Instance Buffer",
                ));
                resources.text.color_text_instance_buffer =
                    Some(InstanceBuffer::<TextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina Color Text Instance Buffer",
                    ));
                resources.text.styled_text_instance_buffer =
                    Some(InstanceBuffer::<StyledTextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina Styled Text Instance Buffer",
                    ));
                resources.text.glyph_styles = Some(crate::backend::GlyphStyleBuffer::new(&device)?);
                resources.text.vibrant_text_instance_buffer =
                    Some(InstanceBuffer::<TextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina Vibrant Text Instance Buffer",
                    ));
                resources.text.extra_text_instance_buffer =
                    Some(InstanceBuffer::<TextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina Extra Text Instance Buffer",
                    ));
                resources.text.rtt_text_instance_buffer =
                    Some(InstanceBuffer::<TextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina RTT Text Instance Buffer",
                    ));
                resources.text.rtt_styled_text_instance_buffer =
                    Some(InstanceBuffer::<StyledTextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina RTT Styled Text Instance Buffer",
                    ));
                #[cfg(feature = "text-sdf")]
                {
                    resources.text.sdf_text_pipeline = sliced.sdf_text;
                    resources.text.sdf_atlas =
                        Some(super::resources::AtlasSlot::Shared(text_slice.sdf_atlas));
                    resources.text.sdf_generator = Some(SdfGenerator::new());
                    #[cfg(feature = "default-fonts")]
                    if let (Some(tr), Some(atlas_slot), Some(sdf_gen)) = (
                        resources.text.text_renderer.as_mut(),
                        resources.text.sdf_atlas.as_mut(),
                        resources.text.sdf_generator.as_ref(),
                    ) {
                        let mut atlas = atlas_slot.lock_mut();
                        if atlas.is_empty() {
                            tr.warm_sdf_ascii(&mut atlas, sdf_gen, &queue);
                            atlas.end_frame();
                        }
                    }
                    resources.text.sdf_text_instance_buffer =
                        Some(InstanceBuffer::<SdfTextInstance>::new(
                            &device,
                            buffer_capacity,
                            "Lumina SDF Text Instance Buffer",
                        ));
                    resources.text.rtt_sdf_text_instance_buffer =
                        Some(InstanceBuffer::<SdfTextInstance>::new(
                            &device,
                            buffer_capacity,
                            "Lumina RTT SDF Text Instance Buffer",
                        ));
                }
            }

            if enable_feedback || set.contains(Pipeline::Feedback) {
                let [(texture_a, view_a, raw_a), (texture_b, view_b, raw_b)] =
                    crate::compositor::resources::feedback_textures(
                        &device,
                        width,
                        height,
                        surface_format,
                    )?;
                resources.feedback_pipeline = Some(FeedbackPipeline::new(&device, surface_format));
                resources.feedback_texture_a = Some(texture_a);
                resources.feedback_texture_b = Some(texture_b);
                resources.feedback_view_a = Some(view_a);
                resources.feedback_view_b = Some(view_b);
                resources.feedback_raw_view_a = raw_a;
                resources.feedback_raw_view_b = raw_b;
            }

            Some(resources)
        } else if let Some(set) = prewarm_set {
            let need_text_pipeline =
                (cfg!(feature = "text") && enable_text) || set.contains(Pipeline::Text);
            let need_styled_text =
                (cfg!(feature = "text") && enable_text) || set.contains(Pipeline::StyledText);
            let regions = max_backdrop_regions.unwrap_or(DEFAULT_MAX_REGIONS);

            let build_text_pipelines = |dev: &wgpu::Device, q: &wgpu::Queue| {
                let tp = need_text_pipeline.then(|| TextPipeline::new(dev, q, surface_format));
                let stp = need_styled_text.then(|| StyledTextPipeline::new(dev, q, surface_format));
                let ctp = set
                    .contains(Pipeline::ColorText)
                    .then(|| ColorTextPipeline::new(dev, q, surface_format));
                let vtp = set.contains(Pipeline::VibrantText).then(|| {
                    let pipeline = VibrantTextPipeline::new_with_queue(dev, q, surface_format);
                    pipeline.init_vertex_buffer(q);
                    pipeline
                });
                (tp, stp, ctp, vtp)
            };

            let build_effect_pipelines = |dev: &wgpu::Device, q: &wgpu::Queue| {
                let blur = set
                    .contains(Pipeline::Blur)
                    .then(|| BlurPipeline::new(dev, surface_format));
                let kawase = set
                    .contains(Pipeline::Kawase)
                    .then(|| KawasePipeline::new(dev, surface_format));
                let dual = set
                    .contains(Pipeline::DualFilter)
                    .then(|| DualFilterPipeline::new(dev, surface_format));
                let mat = set
                    .contains(Pipeline::Material)
                    .then(|| MaterialPipeline::new(dev, q, surface_format, regions));
                (blur, kawase, dual, mat)
            };

            #[cfg(feature = "text")]
            let build_text_renderer = || {
                if bundled_fonts_only {
                    TextRenderer::new_bundled_with_locale(text_locale)
                } else {
                    TextRenderer::new_with_locale(text_locale)
                }
            };

            struct StartupBundle {
                sdf_pipeline: SdfPipeline,
                blit_pipeline: BlitPipeline,
                text_group: (
                    Option<TextPipeline>,
                    Option<StyledTextPipeline>,
                    Option<ColorTextPipeline>,
                    Option<VibrantTextPipeline>,
                ),
                effects_group: (
                    Option<BlurPipeline>,
                    Option<KawasePipeline>,
                    Option<DualFilterPipeline>,
                    Option<MaterialPipeline>,
                ),
                #[cfg(feature = "text")]
                text_renderer: Option<TextRenderer>,
            }

            // Compile startup pipelines (and system font scan when not already
            // prebuilt) concurrently on native: SdfPipeline dominates both warm
            // and cold compilation, so overlapping Blit/Text/StyledText/fonts
            // behind it hides them from startup latency.
            #[cfg(not(target_arch = "wasm32"))]
            let startup = {
                let device_ref = device.as_ref();
                let queue_ref = queue.as_ref();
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
                    let text_handle =
                        scope.spawn(move || build_text_pipelines(device_ref, queue_ref));
                    let effects_handle =
                        scope.spawn(move || build_effect_pipelines(device_ref, queue_ref));

                    #[cfg(feature = "text")]
                    let font_handle = (enable_text && prebuilt.is_none())
                        .then(|| scope.spawn(build_text_renderer));

                    // SdfPipeline is the longest pole; run it on the calling thread.
                    let sdf_pipeline = SdfPipeline::new(device_ref, queue_ref, surface_format);

                    let blit_pipeline = blit_handle.join().map_err(join_err)?;
                    let text_group = text_handle.join().map_err(join_err)?;
                    let effects_group = effects_handle.join().map_err(join_err)?;
                    #[cfg(feature = "text")]
                    let text_renderer = match font_handle {
                        Some(h) => Some(h.join().map_err(join_err)?),
                        None => prebuilt.take(),
                    };

                    Ok(StartupBundle {
                        sdf_pipeline,
                        blit_pipeline,
                        text_group,
                        effects_group,
                        #[cfg(feature = "text")]
                        text_renderer,
                    })
                })?
            };

            #[cfg(target_arch = "wasm32")]
            let startup = StartupBundle {
                sdf_pipeline: SdfPipeline::new(&device, &queue, surface_format),
                blit_pipeline: BlitPipeline::new(&device, surface_format),
                text_group: build_text_pipelines(&device, &queue),
                effects_group: build_effect_pipelines(&device, &queue),
                #[cfg(feature = "text")]
                text_renderer: enable_text
                    .then(|| prebuilt_text_renderer.unwrap_or_else(build_text_renderer)),
            };

            let StartupBundle {
                sdf_pipeline,
                blit_pipeline,
                text_group:
                    (text_pipeline, styled_text_pipeline, color_text_pipeline, vibrant_text_pipeline),
                effects_group:
                    (blur_pipeline, kawase_pipeline, dual_filter_pipeline, material_pipeline),
                #[cfg(feature = "text")]
                    text_renderer: prewarmed_text_renderer,
            } = startup;

            let mut resources = CompositorResources::new_core_with_pipelines(
                &device,
                sdf_pipeline,
                blit_pipeline,
                width,
                height,
                surface_format,
                buffer_capacity,
                state.solid_region_capacity,
                TextResources::from_state(&state.text),
            )?;
            resources.blur_pipeline = blur_pipeline;
            resources.kawase_pipeline = kawase_pipeline;
            resources.dual_filter_pipeline = dual_filter_pipeline;
            resources.material_pipeline = material_pipeline;
            resources.text_pipeline = text_pipeline;
            resources.color_text_pipeline = color_text_pipeline;
            resources.styled_text_pipeline = styled_text_pipeline;
            resources.vibrant_text_pipeline = vibrant_text_pipeline;

            // High-level text resources (if enabled and text feature available)
            #[cfg(feature = "text")]
            if let Some(mut tr) = prewarmed_text_renderer {
                tr.set_scale_factor(scale_factor);

                resources.text.text_renderer = Some(tr);
                resources.text.glyph_atlas = Some(super::resources::AtlasSlot::Owned(
                    GlyphAtlas::with_max_pages(
                        &device,
                        glyph_atlas_size.min(glyph_atlas_max_size),
                        glyph_atlas_max_size,
                        glyph_atlas_max_pages,
                    ),
                ));
                resources.text.color_glyph_atlas = Some(super::resources::AtlasSlot::Owned(
                    ColorGlyphAtlas::with_max_pages(
                        &device,
                        color_glyph_atlas_size.min(color_glyph_atlas_max_size),
                        color_glyph_atlas_max_size,
                        color_glyph_atlas_max_pages,
                    ),
                ));

                // Text buffers start at the quad buffers' capacity and grow
                // within the frame that outgrows them.
                resources.text.text_instance_buffer = Some(InstanceBuffer::<TextInstance>::new(
                    &device,
                    buffer_capacity,
                    "Lumina Text Instance Buffer",
                ));
                resources.text.color_text_instance_buffer =
                    Some(InstanceBuffer::<TextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina Color Text Instance Buffer",
                    ));
                resources.text.styled_text_instance_buffer =
                    Some(InstanceBuffer::<StyledTextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina Styled Text Instance Buffer",
                    ));
                resources.text.glyph_styles = Some(crate::backend::GlyphStyleBuffer::new(&device)?);
                resources.text.vibrant_text_instance_buffer =
                    Some(InstanceBuffer::<TextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina Vibrant Text Instance Buffer",
                    ));
                resources.text.extra_text_instance_buffer =
                    Some(InstanceBuffer::<TextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina Extra Text Instance Buffer",
                    ));
                resources.text.rtt_text_instance_buffer =
                    Some(InstanceBuffer::<TextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina RTT Text Instance Buffer",
                    ));
                resources.text.rtt_styled_text_instance_buffer =
                    Some(InstanceBuffer::<StyledTextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina RTT Styled Text Instance Buffer",
                    ));
            }

            // SDF text resources (when feature enabled and text is enabled)
            #[cfg(feature = "text-sdf")]
            if enable_text {
                resources.text.sdf_text_pipeline =
                    Some(SdfTextPipeline::new(&device, &queue, surface_format));
                resources.text.sdf_atlas = Some(super::resources::AtlasSlot::Owned(
                    SdfAtlas::with_max_pages(
                        &device,
                        SdfAtlas::DEFAULT_SIZE.min(sdf_atlas_max_size),
                        sdf_atlas_max_size,
                        sdf_atlas_max_pages,
                    ),
                ));
                resources.text.sdf_generator = Some(SdfGenerator::new());
                #[cfg(feature = "default-fonts")]
                if let (Some(tr), Some(atlas_slot), Some(sdf_gen)) = (
                    resources.text.text_renderer.as_mut(),
                    resources.text.sdf_atlas.as_mut(),
                    resources.text.sdf_generator.as_ref(),
                ) {
                    let mut atlas = atlas_slot.lock_mut();
                    if atlas.is_empty() {
                        tr.warm_sdf_ascii(&mut atlas, sdf_gen, &queue);
                        atlas.end_frame();
                    }
                }
                resources.text.sdf_text_instance_buffer =
                    Some(InstanceBuffer::<SdfTextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina SDF Text Instance Buffer",
                    ));
                // Transformed-tree RTT passes append into their own buffer (see
                // the field docs on TextResources).
                resources.text.rtt_sdf_text_instance_buffer =
                    Some(InstanceBuffer::<SdfTextInstance>::new(
                        &device,
                        buffer_capacity,
                        "Lumina RTT SDF Text Instance Buffer",
                    ));
            }

            // Feedback resources (trails, tunnels, warp effects)
            if enable_feedback || set.contains(Pipeline::Feedback) {
                let [(texture_a, view_a, raw_a), (texture_b, view_b, raw_b)] =
                    crate::compositor::resources::feedback_textures(
                        &device,
                        width,
                        height,
                        surface_format,
                    )?;
                resources.feedback_pipeline = Some(FeedbackPipeline::new(&device, surface_format));
                resources.feedback_texture_a = Some(texture_a);
                resources.feedback_texture_b = Some(texture_b);
                resources.feedback_view_a = Some(view_a);
                resources.feedback_view_b = Some(view_b);
                resources.feedback_raw_view_a = raw_a;
                resources.feedback_raw_view_b = raw_b;
            }

            resources.color_matrix_pipeline = set
                .contains(Pipeline::ColorMatrix)
                .then(|| ColorMatrixPipeline::new(&device, surface_format));

            Some(resources)
        } else {
            None
        };

        let gpu_timestamps =
            super::gpu_timestamps::GpuTimestamps::try_new(&device, &queue, "builder");

        Ok(Self {
            resources,
            state,
            frame_capture_callback: None,
            frame_number: 0,
            content_layer_cache: super::content_layer::ContentLayerCache::new(),
            recycled_scroll_targets: Vec::new(),
            screen_snapshots: super::screen_snapshot::ScreenSnapshotCache::new(),
            layer_filter_cache: super::layer_filter_cache::LayerFilterCache::new(),
            gpu_timestamps,
            last_render_stats: RenderStats::default(),
            frame_tracker: None,
            #[cfg(feature = "profiler")]
            profiler: super::profiler::Profiler::new(),
            blur_pool_used_this_frame: false,
            blur_pool_idle_frames: 0,
            #[cfg(feature = "text")]
            vibrant_backdrop_used_this_frame: false,
            #[cfg(feature = "text")]
            vibrant_backdrop_idle_frames: 0,
            clip_stencil_used_this_frame: false,
            clip_stencil_idle_frames: 0,
            #[cfg(not(target_arch = "wasm32"))]
            background_warmup: BackgroundWarmup::Idle,
        })
    }

    /// Spawns a background worker after Frame 1 to compile secondary pipelines
    /// off the render thread, eliminating first-interaction shader-compile stalls
    /// while preserving fast cold startup. Idempotent; no-op on wasm32.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn start_background_warmup(
        &mut self,
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
    ) {
        if !matches!(self.background_warmup, BackgroundWarmup::Idle) {
            return;
        }
        let Some(format) = self.state.surface_format else {
            return;
        };
        let Some(resources) = self.resources.as_ref() else {
            return;
        };

        let need_mask_write = resources.sdf_mask_write.is_none();
        let need_masked_blit = resources.masked_blit.is_none();
        let need_stencil_write = resources.sdf_stencil_write.is_none();
        let need_stencil_test = resources.sdf_stencil_test.is_none();
        let need_kawase = resources.kawase_pipeline.is_none();
        let need_dual_filter = resources.dual_filter_pipeline.is_none();
        let need_material = resources.material_pipeline.is_none();
        let need_blur = resources.blur_pipeline.is_none();
        let need_color_matrix = resources.color_matrix_pipeline.is_none();
        let need_layer_filter_color = resources.layer_filter_color.is_none();
        let need_drop_shadow = resources.layer_filter_shadow.is_none();
        let need_mip_pyramid = resources.backdrop_pyramid.is_none();
        let need_color_text = resources.color_text_pipeline.is_none();

        if !(need_mask_write
            || need_masked_blit
            || need_stencil_write
            || need_stencil_test
            || need_kawase
            || need_dual_filter
            || need_material
            || need_blur
            || need_color_matrix
            || need_layer_filter_color
            || need_drop_shadow
            || need_mip_pyramid
            || need_color_text)
        {
            self.background_warmup = BackgroundWarmup::Done;
            return;
        }

        let sdf_ctx = resources.sdf_pipeline.variant_context();
        let blit_ctx = resources.blit_pipeline.masked_variant_context();
        let regions = self.state.max_backdrop_regions;

        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("lumina-pipeline-warmup".into())
            .spawn(move || {
                // Order by likelihood of early interactive use.
                if need_mask_write
                    && tx
                        .send(WarmedPipeline::SdfMaskWrite(
                            sdf_ctx.create_mask_write_variant(&device),
                        ))
                        .is_err()
                {
                    return;
                }
                if need_masked_blit
                    && tx
                        .send(WarmedPipeline::MaskedBlit(blit_ctx.build(&device, format)))
                        .is_err()
                {
                    return;
                }
                if need_stencil_write
                    && tx
                        .send(WarmedPipeline::SdfStencilWrite(
                            sdf_ctx.create_stencil_variant(
                                &device,
                                crate::backend::pipelines::StencilMode::write(1),
                            ),
                        ))
                        .is_err()
                {
                    return;
                }
                if need_stencil_test
                    && tx
                        .send(WarmedPipeline::SdfStencilTest(
                            sdf_ctx.create_stencil_variant(
                                &device,
                                crate::backend::pipelines::StencilMode::test_equal(1),
                            ),
                        ))
                        .is_err()
                {
                    return;
                }
                if need_kawase
                    && tx
                        .send(WarmedPipeline::Kawase(KawasePipeline::new(&device, format)))
                        .is_err()
                {
                    return;
                }
                if need_dual_filter
                    && tx
                        .send(WarmedPipeline::DualFilter(DualFilterPipeline::new(
                            &device, format,
                        )))
                        .is_err()
                {
                    return;
                }
                if need_material {
                    let mat = MaterialPipeline::new(&device, &queue, format, regions);
                    mat.prewarm_dynamic(&device);
                    if tx.send(WarmedPipeline::Material(Box::new(mat))).is_err() {
                        return;
                    }
                }
                if need_blur
                    && tx
                        .send(WarmedPipeline::Blur(BlurPipeline::new(&device, format)))
                        .is_err()
                {
                    return;
                }
                if need_color_matrix
                    && tx
                        .send(WarmedPipeline::ColorMatrix(ColorMatrixPipeline::new(
                            &device, format,
                        )))
                        .is_err()
                {
                    return;
                }
                if need_layer_filter_color
                    && tx
                        .send(WarmedPipeline::LayerFilterColor(
                            ColorMatrixPipeline::new_premultiplied(&device, format),
                        ))
                        .is_err()
                {
                    return;
                }
                if need_drop_shadow
                    && tx
                        .send(WarmedPipeline::DropShadow(
                            crate::backend::pipelines::DropShadowPipeline::new(&device, format),
                        ))
                        .is_err()
                {
                    return;
                }
                if need_mip_pyramid
                    && tx
                        .send(WarmedPipeline::MipPyramid(
                            crate::backend::pipelines::MipPyramidPipeline::new(&device, format),
                        ))
                        .is_err()
                {
                    return;
                }
                if need_color_text {
                    let _ = tx.send(WarmedPipeline::ColorText(ColorTextPipeline::new(
                        &device, &queue, format,
                    )));
                }
            });

        self.background_warmup = match spawned {
            Ok(_) => BackgroundWarmup::Running(rx),
            Err(_) => BackgroundWarmup::Done,
        };
    }

    /// Non-blockingly installs any pipelines finished by the background warmup
    /// thread into `self.resources`.
    pub(crate) fn drain_background_warmup(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let BackgroundWarmup::Running(ref rx) = self.background_warmup else {
                return;
            };
            let mut disconnected = false;
            let device = self.state.stored_device.clone();

            if let Some(resources) = self.resources.as_mut() {
                loop {
                    match rx.try_recv() {
                        Ok(item) => match item {
                            WarmedPipeline::SdfMaskWrite(p) => {
                                if resources.sdf_mask_write.is_none() {
                                    resources.sdf_mask_write = Some(p);
                                }
                            }
                            WarmedPipeline::MaskedBlit(p) => {
                                if resources.masked_blit.is_none() {
                                    resources.masked_blit = Some(p);
                                }
                            }
                            WarmedPipeline::SdfStencilWrite(p) => {
                                if resources.sdf_stencil_write.is_none() {
                                    resources.sdf_stencil_write = Some(p);
                                }
                            }
                            WarmedPipeline::SdfStencilTest(p) => {
                                if resources.sdf_stencil_test.is_none() {
                                    resources.sdf_stencil_test = Some(p);
                                }
                            }
                            WarmedPipeline::Kawase(p) => {
                                if resources.kawase_pipeline.is_none() {
                                    resources.kawase_pipeline = Some(p);
                                }
                            }
                            WarmedPipeline::DualFilter(p) => {
                                if resources.dual_filter_pipeline.is_none() {
                                    resources.dual_filter_pipeline = Some(p);
                                }
                            }
                            WarmedPipeline::Material(mut p) => {
                                if resources.material_pipeline.is_none() {
                                    if let Some(ref dev) = device {
                                        p.update_polygon_buffer(
                                            dev,
                                            resources.polygons.gpu_buffer(),
                                            resources.polygons.vertices_gpu_buffer(),
                                        );
                                    }
                                    resources.material_pipeline = Some(*p);
                                }
                            }
                            WarmedPipeline::Blur(p) => {
                                if resources.blur_pipeline.is_none() {
                                    resources.blur_pipeline = Some(p);
                                }
                            }
                            WarmedPipeline::ColorMatrix(p) => {
                                if resources.color_matrix_pipeline.is_none() {
                                    resources.color_matrix_pipeline = Some(p);
                                }
                            }
                            WarmedPipeline::LayerFilterColor(p) => {
                                if resources.layer_filter_color.is_none() {
                                    resources.layer_filter_color = Some(p);
                                }
                            }
                            WarmedPipeline::DropShadow(p) => {
                                if resources.layer_filter_shadow.is_none() {
                                    resources.layer_filter_shadow = Some(p);
                                }
                            }
                            WarmedPipeline::MipPyramid(p) => {
                                if resources.backdrop_pyramid.is_none() {
                                    resources.backdrop_pyramid = Some(p);
                                }
                            }
                            WarmedPipeline::ColorText(p) => {
                                if resources.color_text_pipeline.is_none() {
                                    resources.color_text_pipeline = Some(p);
                                }
                            }
                        },
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
            }
            if disconnected {
                self.background_warmup = BackgroundWarmup::Done;
            }
        }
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
            self.resources = Some(CompositorResources::new_core(
                device,
                queue,
                width,
                height,
                format,
                self.state.buffer_capacity,
                self.state.solid_region_capacity,
                TextResources::from_state(&self.state.text),
            )?);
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
                    pipeline.update_polygon_buffer(
                        device,
                        resources.polygons.gpu_buffer(),
                        resources.polygons.vertices_gpu_buffer(),
                    );
                    resources.material_pipeline = Some(pipeline);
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

        let mut resources = CompositorResources::new_core(
            &device,
            &queue,
            width,
            height,
            format,
            state.buffer_capacity,
            state.solid_region_capacity,
            TextResources::from_state(&state.text),
        )?;

        // Initialize optional pipelines (all available for game engine integration)
        resources.blur_pipeline = Some(BlurPipeline::new(&device, format));
        resources.kawase_pipeline = Some(KawasePipeline::new(&device, format));
        resources.dual_filter_pipeline = Some(DualFilterPipeline::new(&device, format));
        resources.material_pipeline = Some(MaterialPipeline::new(
            &device,
            &queue,
            format,
            state.max_backdrop_regions,
        ));
        resources.text_pipeline = Some(TextPipeline::new(&device, &queue, format));

        let gpu_timestamps =
            super::gpu_timestamps::GpuTimestamps::try_new(&device, &queue, "from_device");

        Ok(Self {
            resources: Some(resources),
            state,
            frame_capture_callback: None,
            frame_number: 0,
            content_layer_cache: super::content_layer::ContentLayerCache::new(),
            recycled_scroll_targets: Vec::new(),
            screen_snapshots: super::screen_snapshot::ScreenSnapshotCache::new(),
            layer_filter_cache: super::layer_filter_cache::LayerFilterCache::new(),
            gpu_timestamps,
            last_render_stats: RenderStats::default(),
            frame_tracker: None,
            #[cfg(feature = "profiler")]
            profiler: super::profiler::Profiler::new(),
            blur_pool_used_this_frame: false,
            blur_pool_idle_frames: 0,
            #[cfg(feature = "text")]
            vibrant_backdrop_used_this_frame: false,
            #[cfg(feature = "text")]
            vibrant_backdrop_idle_frames: 0,
            clip_stencil_used_this_frame: false,
            clip_stencil_idle_frames: 0,
            #[cfg(not(target_arch = "wasm32"))]
            background_warmup: BackgroundWarmup::Idle,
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
        if let Some(ref mut resources) = self.resources {
            resources.text.set_scale_factor(clamped);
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
            && let Some(ref mut text_renderer) = resources.text.text_renderer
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
            && let Some(ref mut text_renderer) = resources.text.text_renderer
        {
            text_renderer.set_glyph_dilation(dilation);
        }
    }

    /// Sets the platform contrast curve applied to monochrome glyph coverage
    /// (see [`GlyphContrast`](crate::text::GlyphContrast)). Takes effect on
    /// the next frame.
    #[cfg(feature = "text")]
    pub fn set_glyph_contrast(&mut self, contrast: crate::text::GlyphContrast) {
        self.state.text.glyph_contrast = contrast;
        self.state.blur_cache.clear();
        self.state.scene_damage.request_full_redraw();
        if let Some(ref mut resources) = self.resources {
            resources.text.glyph_contrast = contrast;
        }
    }

    /// The platform contrast curve applied to monochrome glyph coverage (see
    /// [`set_glyph_contrast`](Self::set_glyph_contrast)).
    #[cfg(feature = "text")]
    pub fn glyph_contrast(&self) -> crate::text::GlyphContrast {
        self.state.text.glyph_contrast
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
        self.state.text.text_blend_space = space;
    }

    /// The space glyph coverage is blended in (see
    /// [`set_text_blend_space`](Self::set_text_blend_space)).
    #[cfg(feature = "text")]
    pub fn text_blend_space(&self) -> crate::backend::BlendSpace {
        self.state.text.text_blend_space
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
        self.gpu_timestamps.is_some()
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
    /// Needed for calling
    /// [`Profiler::begin_frame`](super::profiler::Profiler::begin_frame) and
    /// [`Profiler::end_frame`](super::profiler::Profiler::end_frame).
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
        self.state.text.text_instance_cache.frame_stats()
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
        if let Some(resources) = self.resources.as_mut() {
            resources.text.drain_fidelity(&mut self.state.fidelity);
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

    /// Single-pass simple-path backdrop scan: counts dropped composite
    /// requests (`Dropped::SimplePathBackdrop`) and materializes reduced-
    /// transparency solid fallbacks only when at least one quad falls back.
    pub(crate) fn note_and_apply_simple_backdrops<'q>(
        &mut self,
        quads: &'q [QuadInstance],
    ) -> std::borrow::Cow<'q, [QuadInstance]> {
        let Some(resources) = self.resources.as_ref() else {
            return std::borrow::Cow::Borrowed(quads);
        };
        let mut asking = 0usize;
        let mut any_fallback = false;
        let default_config = self.state.backdrop_config;
        let preferences = self.state.preferences;

        for quad in quads {
            if !quad.has_backdrop() && quad.material_id == 0 {
                continue;
            }
            match BackdropNeed::of(
                quad,
                resources.materials.get(quad.material_id),
                default_config,
                preferences,
            ) {
                BackdropNeed::None => {}
                BackdropNeed::Composite => asking += 1,
                BackdropNeed::Fallback(_) => any_fallback = true,
            }
        }

        self.note_dropped(super::Dropped::SimplePathBackdrop, asking);
        if !any_fallback {
            return std::borrow::Cow::Borrowed(quads);
        }
        self.with_transparency_fallbacks(quads)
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
            .text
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
        &self.state.text.text_hit_caches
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
        self.state.text.ime_caret_rect()
    }

    /// Returns the logical window-space `(start, end)` edge rectangles of the
    /// active text selection rendered this frame, or `None` when nothing has a
    /// non-empty selection (or the `text` feature is off).
    pub fn ime_selection_rects(&self) -> Option<(crate::layout::Rect, crate::layout::Rect)> {
        self.state.text.ime_selection_rects()
    }

    /// Returns the logical window-space `(start, end)` selection edge
    /// rectangles for the keyed text view rendered this frame, or `None` when
    /// `key` has no non-empty selection (or the `text` feature is off).
    pub fn text_selection_endpoints(
        &self,
        key: &str,
    ) -> Option<(crate::layout::Rect, crate::layout::Rect)> {
        self.state.text.text_selection_endpoints(key)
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
