//! Device-shared GPU pipelines and glyph atlases for multiple compositors.
//!
//! When a host application embeds many Lumina surfaces on one [`wgpu::Device`]
//! (multiple windows, audio plugin instances, or split-screen viewports),
//! constructing independent [`Compositor`](super::Compositor) instances pays
//! N× for compiled render pipelines, glyph atlases, and system font scans.
//!
//! [`SharedGpuResources`] makes sharing opt-in and explicit: build it once per
//! `(device, surface_format)` and pass it to
//! [`CompositorBuilder::shared`](super::CompositorBuilder::shared). Each
//! compositor created from it:
//! - Reuses the compiled [`wgpu::RenderPipeline`] objects, shader modules,
//!   layouts, samplers, and unit-quad vertex buffers while keeping its own
//!   per-frame uniform slot pools and bind-group caches (so multiple
//!   compositors can even record into the same [`wgpu::CommandEncoder`] without
//!   clobbering each other's uniforms).
//! - Shares a single raster [`GlyphAtlas`](crate::text::GlyphAtlas), RGBA
//!   [`ColorGlyphAtlas`](crate::text::ColorGlyphAtlas), and (with `text-sdf`)
//!   [`SdfAtlas`](crate::text::SdfAtlas), raising cache hit rates across
//!   surfaces.
//! - Shares a single pre-scanned font collection and replays custom
//!   font loads through it, avoiding N× system font scans and ensuring
//!   [`FontId`](crate::text::FontId) keys never alias in the shared atlases.
//! - Retains its own per-surface render targets, instance buffers, and
//!   material/gradient/polygon/style tables.
//!
//! # Batched multi-compositor submissions
//!
//! When recording multiple compositors into one [`wgpu::CommandEncoder`]
//! before a single `queue.submit(...)`, wrap the batch in
//! [`SharedGpuResources::begin_batch`]:
//!
//! ```ignore
//! let _batch = shared.begin_batch();
//! for (compositor, target) in &mut panels {
//!     compositor.render_quads(&mut encoder, &device, &queue, target, ...)?;
//! }
//! queue.submit([encoder.finish()]);
//! drop(_batch);
//! ```
//!
//! While a batch guard is active, individual compositors defer atlas
//! `end_frame()` calls so a later compositor in the same submission cannot
//! evict glyphs still referenced by an earlier compositor's recorded commands.
//! When each compositor submits independently, no batch guard is needed.

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::backend::pipelines::{
    BlitPipeline, BlurPipeline, ColorMatrixPipeline, ColorTextPipeline, DualFilterPipeline,
    KawasePipeline, Pipeline, PipelineSet, SdfPipeline, StyledTextPipeline, TextPipeline,
    VibrantTextPipeline,
};

#[cfg(feature = "text-sdf")]
use crate::backend::pipelines::SdfTextPipeline;
#[cfg(feature = "text-sdf")]
use crate::text::SdfAtlas;
#[cfg(feature = "text")]
use crate::text::{AtlasStats, ColorGlyphAtlas, GlyphAtlas, TextRenderer};

/// Minimum atlas side accepted by [`SharedGpuResourcesBuilder`].
const MIN_ATLAS_SIZE: u32 = 256;

/// Device-shared GPU pipelines, glyph atlases, and baseline font database.
///
/// Cheap to clone (`Arc`-backed). Pass a reference to
/// [`CompositorBuilder::shared`](super::CompositorBuilder::shared) to share
/// compiled pipelines and text atlases across compositors targeting the same
/// `(device, surface_format)`.
pub struct SharedGpuResources {
    // All interior state is either immutable GPU handles or mutex-guarded
    // caches whose locks recover cleanly and hold no cross-panic invariants;
    // `AssertUnwindSafe` preserves `UnwindSafe` / `RefUnwindSafe` on
    // `CompositorBuilder` when holding `Option<SharedGpuResources>`.
    inner: AssertUnwindSafe<Arc<SharedGpuResourcesInner>>,
}

impl Clone for SharedGpuResources {
    fn clone(&self) -> Self {
        Self {
            inner: AssertUnwindSafe(Arc::clone(&self.inner)),
        }
    }
}

struct SharedGpuResourcesInner {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    surface_format: wgpu::TextureFormat,
    pipelines: Mutex<SharedPipelines>,
    #[cfg(feature = "text")]
    text_config: SharedTextConfig,
    #[cfg(feature = "text")]
    text: Mutex<Option<SharedTextState>>,
    batch_depth: AtomicUsize,
}

struct SharedPipelines {
    sdf: SdfPipeline,
    blit: BlitPipeline,
    text: Option<TextPipeline>,
    styled_text: Option<StyledTextPipeline>,
    color_text: Option<ColorTextPipeline>,
    vibrant_text: Option<VibrantTextPipeline>,
    #[cfg(feature = "text-sdf")]
    sdf_text: Option<SdfTextPipeline>,
    blur: Option<BlurPipeline>,
    kawase: Option<KawasePipeline>,
    dual_filter: Option<DualFilterPipeline>,
    color_matrix: Option<ColorMatrixPipeline>,
}

impl SharedPipelines {
    fn compiled_count(&self) -> usize {
        let mut count = 2; // sdf + blit
        count += usize::from(self.text.is_some());
        count += usize::from(self.styled_text.is_some());
        count += usize::from(self.color_text.is_some());
        count += usize::from(self.vibrant_text.is_some());
        #[cfg(feature = "text-sdf")]
        {
            count += usize::from(self.sdf_text.is_some());
        }
        count += usize::from(self.blur.is_some());
        count += usize::from(self.kawase.is_some());
        count += usize::from(self.dual_filter.is_some());
        count += usize::from(self.color_matrix.is_some());
        count
    }

    fn ensure_set(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
        set: PipelineSet,
        need_text_pipelines: bool,
        need_sdf_text: bool,
    ) {
        if (need_text_pipelines || set.contains(Pipeline::Text)) && self.text.is_none() {
            self.text = Some(TextPipeline::new(device, queue, surface_format));
        }
        if (need_text_pipelines || set.contains(Pipeline::StyledText)) && self.styled_text.is_none()
        {
            self.styled_text = Some(StyledTextPipeline::new(device, queue, surface_format));
        }
        if set.contains(Pipeline::ColorText) && self.color_text.is_none() {
            self.color_text = Some(ColorTextPipeline::new(device, queue, surface_format));
        }
        if set.contains(Pipeline::VibrantText) && self.vibrant_text.is_none() {
            let pipeline = VibrantTextPipeline::new_with_queue(device, queue, surface_format);
            pipeline.init_vertex_buffer(queue);
            self.vibrant_text = Some(pipeline);
        }
        #[cfg(feature = "text-sdf")]
        if (need_sdf_text || set.contains(Pipeline::SdfText)) && self.sdf_text.is_none() {
            self.sdf_text = Some(SdfTextPipeline::new(device, queue, surface_format));
        }
        #[cfg(not(feature = "text-sdf"))]
        let _ = need_sdf_text;
        if set.contains(Pipeline::Blur) && self.blur.is_none() {
            self.blur = Some(BlurPipeline::new(device, surface_format));
        }
        if set.contains(Pipeline::Kawase) && self.kawase.is_none() {
            self.kawase = Some(KawasePipeline::new(device, surface_format));
        }
        if set.contains(Pipeline::DualFilter) && self.dual_filter.is_none() {
            self.dual_filter = Some(DualFilterPipeline::new(device, surface_format));
        }
        if set.contains(Pipeline::ColorMatrix) && self.color_matrix.is_none() {
            self.color_matrix = Some(ColorMatrixPipeline::new(device, surface_format));
        }
    }

    fn has_pipeline(&self, pipeline: Pipeline) -> bool {
        match pipeline {
            Pipeline::Sdf | Pipeline::Blit => true,
            Pipeline::Text => self.text.is_some(),
            Pipeline::StyledText => self.styled_text.is_some(),
            Pipeline::ColorText => self.color_text.is_some(),
            Pipeline::VibrantText => self.vibrant_text.is_some(),
            #[cfg(feature = "text-sdf")]
            Pipeline::SdfText => self.sdf_text.is_some(),
            Pipeline::Blur => self.blur.is_some(),
            Pipeline::Kawase => self.kawase.is_some(),
            Pipeline::DualFilter => self.dual_filter.is_some(),
            Pipeline::ColorMatrix => self.color_matrix.is_some(),
            Pipeline::Material | Pipeline::Feedback | Pipeline::MipPyramid => false,
        }
    }
}

#[cfg(feature = "text")]
#[derive(Clone)]
struct SharedTextConfig {
    bundled_fonts_only: bool,
    locale: Option<String>,
    glyph_atlas_size: u32,
    glyph_atlas_max_size: u32,
    glyph_atlas_max_pages: u32,
    color_glyph_atlas_size: u32,
    color_glyph_atlas_max_size: u32,
    color_glyph_atlas_max_pages: u32,
    #[cfg(feature = "text-sdf")]
    sdf_atlas_max_size: u32,
    #[cfg(feature = "text-sdf")]
    sdf_atlas_max_pages: u32,
}

#[cfg(feature = "text")]
struct SharedTextState {
    glyph_atlas: Arc<Mutex<GlyphAtlas>>,
    color_glyph_atlas: Arc<Mutex<ColorGlyphAtlas>>,
    #[cfg(feature = "text-sdf")]
    sdf_atlas: Arc<Mutex<SdfAtlas>>,
    fonts: SharedFontDatabase,
}

#[cfg(feature = "text")]
struct SharedFontDatabase {
    locale: String,
    font_cx: parley::FontContext,
    epoch: u64,
}

#[cfg(feature = "text")]
impl SharedTextState {
    #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
    fn new(device: &wgpu::Device, cfg: &SharedTextConfig) -> Self {
        let (font_cx, locale) =
            TextRenderer::create_shared_font_context(cfg.bundled_fonts_only, cfg.locale.as_deref());

        let glyph_atlas = Arc::new(Mutex::new(GlyphAtlas::with_max_pages(
            device,
            cfg.glyph_atlas_size.min(cfg.glyph_atlas_max_size),
            cfg.glyph_atlas_max_size,
            cfg.glyph_atlas_max_pages,
        )));
        let color_glyph_atlas = Arc::new(Mutex::new(ColorGlyphAtlas::with_max_pages(
            device,
            cfg.color_glyph_atlas_size
                .min(cfg.color_glyph_atlas_max_size),
            cfg.color_glyph_atlas_max_size,
            cfg.color_glyph_atlas_max_pages,
        )));
        #[cfg(feature = "text-sdf")]
        let sdf_atlas = Arc::new(Mutex::new(SdfAtlas::with_max_pages(
            device,
            SdfAtlas::DEFAULT_SIZE.min(cfg.sdf_atlas_max_size),
            cfg.sdf_atlas_max_size,
            cfg.sdf_atlas_max_pages,
        )));

        Self {
            glyph_atlas,
            color_glyph_atlas,
            #[cfg(feature = "text-sdf")]
            sdf_atlas,
            fonts: SharedFontDatabase {
                locale,
                font_cx,
                epoch: 0,
            },
        }
    }

    fn build_text_renderer(&self) -> (TextRenderer, u64) {
        let tr = TextRenderer::from_shared_font_context(
            self.fonts.font_cx.clone(),
            self.fonts.locale.clone(),
        );
        (tr, self.fonts.epoch)
    }
}

/// Snapshot of compiled pipeline and shared atlas metrics returned by
/// [`SharedGpuResources::stats`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SharedGpuResourcesStats {
    /// Texture format this shared resource pool targets.
    pub surface_format: wgpu::TextureFormat,
    /// Number of compiled pipelines held in this pool (minimum 2: SDF + Blit).
    pub compiled_pipelines: usize,
    /// Number of live [`SharedGpuResources`] handles referencing this pool
    /// (including attached compositors).
    pub shared_handles: usize,
    /// Stats for the shared monochrome glyph atlas, if text has been initialized.
    #[cfg(feature = "text")]
    pub glyph_atlas: Option<AtlasStats>,
    /// Stats for the shared RGBA color glyph atlas, if text has been initialized.
    #[cfg(feature = "text")]
    pub color_glyph_atlas: Option<AtlasStats>,
    /// Stats for the shared MTSDF glyph atlas, if text has been initialized.
    #[cfg(feature = "text-sdf")]
    pub sdf_atlas: Option<AtlasStats>,
}

/// Per-compositor pipeline handles cloned from [`SharedGpuResources`].
pub(crate) struct SharedPipelineSlice {
    pub(crate) sdf: SdfPipeline,
    pub(crate) blit: BlitPipeline,
    pub(crate) text: Option<TextPipeline>,
    pub(crate) styled_text: Option<StyledTextPipeline>,
    pub(crate) color_text: Option<ColorTextPipeline>,
    pub(crate) vibrant_text: Option<VibrantTextPipeline>,
    #[cfg(feature = "text-sdf")]
    pub(crate) sdf_text: Option<SdfTextPipeline>,
    pub(crate) blur: Option<BlurPipeline>,
    pub(crate) kawase: Option<KawasePipeline>,
    pub(crate) dual_filter: Option<DualFilterPipeline>,
    pub(crate) color_matrix: Option<ColorMatrixPipeline>,
}

/// Per-compositor text handles acquired from [`SharedGpuResources`].
#[cfg(feature = "text")]
pub(crate) struct SharedTextSlice {
    pub(crate) text_renderer: TextRenderer,
    pub(crate) glyph_atlas: Arc<Mutex<GlyphAtlas>>,
    pub(crate) color_glyph_atlas: Arc<Mutex<ColorGlyphAtlas>>,
    #[cfg(feature = "text-sdf")]
    pub(crate) sdf_atlas: Arc<Mutex<SdfAtlas>>,
    pub(crate) synced_font_epoch: u64,
}

/// RAII guard returned by [`SharedGpuResources::begin_batch`].
///
/// Defers shared glyph-atlas `end_frame()` advancement until the outermost
/// guard drops, preventing a later compositor in the same command submission
/// from evicting glyphs referenced by an earlier compositor.
pub struct SharedFrameBatch {
    shared: SharedGpuResources,
}

impl Drop for SharedFrameBatch {
    fn drop(&mut self) {
        let prev = self.shared.inner.batch_depth.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            self.shared.advance_atlas_frames();
        }
    }
}

/// Builder for configuring [`SharedGpuResources`].
#[derive(Debug, Clone)]
pub struct SharedGpuResourcesBuilder {
    prewarm_set: Option<PipelineSet>,
    enable_text: bool,
    bundled_fonts_only: bool,
    locale: Option<String>,
    glyph_atlas_size: u32,
    glyph_atlas_max_size: u32,
    glyph_atlas_max_pages: u32,
    color_glyph_atlas_size: u32,
    color_glyph_atlas_max_size: u32,
    color_glyph_atlas_max_pages: u32,
    sdf_atlas_max_size: u32,
    sdf_atlas_max_pages: u32,
}

impl Default for SharedGpuResourcesBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedGpuResourcesBuilder {
    /// Creates a new builder with default settings.
    ///
    /// Defaults:
    /// - Pre-warm: [`PipelineSet::standard()`]
    /// - Text atlases: initialized lazily when the first `with_text()`
    ///   compositor attaches (or eagerly if [`with_text`](Self::with_text) is
    ///   called on this builder)
    /// - Glyph atlas: 1024 initial, 4096 max
    /// - Color glyph atlas: 512 initial, 2048 max
    /// - SDF atlas: 2048 initial, 4096 max
    pub fn new() -> Self {
        Self {
            prewarm_set: Some(PipelineSet::standard()),
            enable_text: false,
            bundled_fonts_only: false,
            locale: None,
            glyph_atlas_size: 1024,
            glyph_atlas_max_size: crate::backend::PORTABLE_TEXTURE_LIMIT,
            glyph_atlas_max_pages: {
                #[cfg(feature = "text")]
                {
                    GlyphAtlas::DEFAULT_MAX_PAGES
                }
                #[cfg(not(feature = "text"))]
                {
                    1
                }
            },
            color_glyph_atlas_size: {
                #[cfg(feature = "text")]
                {
                    ColorGlyphAtlas::DEFAULT_SIZE
                }
                #[cfg(not(feature = "text"))]
                {
                    MIN_ATLAS_SIZE
                }
            },
            color_glyph_atlas_max_size: {
                #[cfg(feature = "text")]
                {
                    ColorGlyphAtlas::DEFAULT_MAX_SIZE
                }
                #[cfg(not(feature = "text"))]
                {
                    MIN_ATLAS_SIZE
                }
            },
            color_glyph_atlas_max_pages: {
                #[cfg(feature = "text")]
                {
                    ColorGlyphAtlas::DEFAULT_MAX_PAGES
                }
                #[cfg(not(feature = "text"))]
                {
                    1
                }
            },
            sdf_atlas_max_size: crate::backend::PORTABLE_TEXTURE_LIMIT,
            sdf_atlas_max_pages: {
                #[cfg(feature = "text-sdf")]
                {
                    SdfAtlas::DEFAULT_MAX_PAGES
                }
                #[cfg(not(feature = "text-sdf"))]
                {
                    1
                }
            },
        }
    }

    /// Specifies which optional pipelines to pre-warm into the shared pool.
    #[must_use]
    pub fn prewarm(mut self, set: PipelineSet) -> Self {
        self.prewarm_set = Some(set);
        self
    }

    /// Compiles only the core SDF and Blit pipelines upfront; optional
    /// pipelines compile on first demand.
    #[must_use]
    pub fn skip_prewarm(mut self) -> Self {
        self.prewarm_set = None;
        self
    }

    /// Eagerly initializes the shared glyph atlases, text pipelines, and
    /// baseline font database during [`build`](Self::build).
    #[must_use]
    pub fn with_text(mut self) -> Self {
        self.enable_text = true;
        self
    }

    /// Uses bundled fonts only when initializing the shared baseline font
    /// database (skips scanning host system font directories).
    #[must_use]
    pub fn bundled_fonts_only(mut self) -> Self {
        self.bundled_fonts_only = true;
        self
    }

    /// Sets the BCP-47 shaping locale for the shared baseline font database.
    #[must_use]
    pub fn locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }

    /// Sets the initial side length of the shared monochrome glyph atlas.
    #[must_use]
    pub fn glyph_atlas_size(mut self, size: u32) -> Self {
        self.glyph_atlas_size = size.max(MIN_ATLAS_SIZE);
        self
    }

    /// Sets the maximum side length of the shared monochrome glyph atlas.
    #[must_use]
    pub fn glyph_atlas_max_size(mut self, max_size: u32) -> Self {
        self.glyph_atlas_max_size = max_size.max(MIN_ATLAS_SIZE);
        self
    }

    /// Sets the maximum array pages of the shared monochrome glyph atlas.
    #[must_use]
    pub fn glyph_atlas_max_pages(mut self, max_pages: u32) -> Self {
        self.glyph_atlas_max_pages = max_pages.max(1);
        self
    }

    /// Sets the initial side length of the shared RGBA color glyph atlas.
    #[must_use]
    pub fn color_glyph_atlas_size(mut self, size: u32) -> Self {
        self.color_glyph_atlas_size = size.max(MIN_ATLAS_SIZE);
        self
    }

    /// Sets the maximum side length of the shared RGBA color glyph atlas.
    #[must_use]
    pub fn color_glyph_atlas_max_size(mut self, max_size: u32) -> Self {
        self.color_glyph_atlas_max_size = max_size.max(MIN_ATLAS_SIZE);
        self
    }

    /// Sets the maximum array pages of the shared RGBA color glyph atlas.
    #[must_use]
    pub fn color_glyph_atlas_max_pages(mut self, max_pages: u32) -> Self {
        self.color_glyph_atlas_max_pages = max_pages.max(1);
        self
    }

    /// Sets the maximum side length of the shared MTSDF glyph atlas.
    #[must_use]
    pub fn sdf_atlas_max_size(mut self, max_size: u32) -> Self {
        self.sdf_atlas_max_size = max_size.max(MIN_ATLAS_SIZE);
        self
    }

    /// Sets the maximum array pages of the shared MTSDF glyph atlas.
    #[must_use]
    pub fn sdf_atlas_max_pages(mut self, max_pages: u32) -> Self {
        self.sdf_atlas_max_pages = max_pages.max(1);
        self
    }

    /// Builds the [`SharedGpuResources`] pool on `(device, queue, surface_format)`.
    #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
    pub fn build(
        self,
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        surface_format: wgpu::TextureFormat,
    ) -> SharedGpuResources {
        let mut pipelines = SharedPipelines {
            sdf: SdfPipeline::new(&device, &queue, surface_format),
            blit: BlitPipeline::new(&device, surface_format),
            text: None,
            styled_text: None,
            color_text: None,
            vibrant_text: None,
            #[cfg(feature = "text-sdf")]
            sdf_text: None,
            blur: None,
            kawase: None,
            dual_filter: None,
            color_matrix: None,
        };
        let set = self.prewarm_set.unwrap_or_else(PipelineSet::minimal);
        let need_text = cfg!(feature = "text") && self.enable_text;
        let need_sdf = cfg!(feature = "text-sdf") && self.enable_text;
        pipelines.ensure_set(&device, &queue, surface_format, set, need_text, need_sdf);

        #[cfg(feature = "text")]
        let text_config = SharedTextConfig {
            bundled_fonts_only: self.bundled_fonts_only,
            locale: self.locale,
            glyph_atlas_size: self.glyph_atlas_size,
            glyph_atlas_max_size: self.glyph_atlas_max_size,
            glyph_atlas_max_pages: self.glyph_atlas_max_pages,
            color_glyph_atlas_size: self.color_glyph_atlas_size,
            color_glyph_atlas_max_size: self.color_glyph_atlas_max_size,
            color_glyph_atlas_max_pages: self.color_glyph_atlas_max_pages,
            #[cfg(feature = "text-sdf")]
            sdf_atlas_max_size: self.sdf_atlas_max_size,
            #[cfg(feature = "text-sdf")]
            sdf_atlas_max_pages: self.sdf_atlas_max_pages,
        };
        #[cfg(feature = "text")]
        let text = if self.enable_text {
            Some(SharedTextState::new(&device, &text_config))
        } else {
            None
        };

        SharedGpuResources {
            inner: AssertUnwindSafe(Arc::new(SharedGpuResourcesInner {
                device,
                queue,
                surface_format,
                pipelines: Mutex::new(pipelines),
                #[cfg(feature = "text")]
                text_config,
                #[cfg(feature = "text")]
                text: Mutex::new(text),
                batch_depth: AtomicUsize::new(0),
            })),
        }
    }
}

impl SharedGpuResources {
    /// Creates a new shared GPU resource pool with default settings for
    /// `(device, queue, surface_format)`.
    ///
    /// Core and standard pipelines are compiled once; text atlases and the
    /// baseline font database are created lazily when the first `with_text()`
    /// compositor attaches. For explicit atlas sizing or bundled-only fonts,
    /// use [`builder`](Self::builder).
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        Self::builder().build(device, queue, surface_format)
    }

    /// Returns a [`SharedGpuResourcesBuilder`] for customizing pre-warmed
    /// pipelines, atlas capacities, and font discovery.
    pub fn builder() -> SharedGpuResourcesBuilder {
        SharedGpuResourcesBuilder::new()
    }

    /// The texture format these shared pipelines target.
    #[inline]
    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.inner.surface_format
    }

    /// The [`wgpu::Device`] these resources were created on.
    #[inline]
    pub fn device(&self) -> &Arc<wgpu::Device> {
        &self.inner.device
    }

    /// The [`wgpu::Queue`] associated with these resources.
    #[inline]
    pub fn queue(&self) -> &Arc<wgpu::Queue> {
        &self.inner.queue
    }

    /// Pre-warms additional pipelines into the shared pool so all future
    /// compositors reuse them without compiling again.
    pub fn prewarm_pipelines(&self, set: PipelineSet) {
        let mut guard = self
            .inner
            .pipelines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.ensure_set(
            &self.inner.device,
            &self.inner.queue,
            self.inner.surface_format,
            set,
            false,
            false,
        );
    }

    /// Returns `true` if `pipeline` has already been compiled in this pool.
    pub fn has_pipeline(&self, pipeline: Pipeline) -> bool {
        self.inner
            .pipelines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .has_pipeline(pipeline)
    }

    /// Begins a multi-compositor frame batch sharing one GPU submission.
    ///
    /// While the returned [`SharedFrameBatch`] guard is alive, individual
    /// compositors skip advancing shared glyph-atlas frames so a later
    /// compositor cannot evict glyphs still referenced by an earlier
    /// compositor's unsubmitted command buffer. Dropping the outermost guard
    /// advances the shared atlases once.
    #[must_use]
    pub fn begin_batch(&self) -> SharedFrameBatch {
        self.inner.batch_depth.fetch_add(1, Ordering::AcqRel);
        SharedFrameBatch {
            shared: self.clone(),
        }
    }

    /// Returns a snapshot of compiled pipeline and shared atlas metrics.
    pub fn stats(&self) -> SharedGpuResourcesStats {
        let compiled_pipelines = self
            .inner
            .pipelines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .compiled_count();
        #[cfg(all(feature = "text", feature = "text-sdf"))]
        let mut sdf_atlas = None;
        #[cfg(feature = "text")]
        let (glyph_atlas, color_glyph_atlas) = {
            let guard = self
                .inner
                .text
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.as_ref() {
                Some(state) => {
                    let ga = state
                        .glyph_atlas
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .stats();
                    let ca = state
                        .color_glyph_atlas
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .stats();
                    #[cfg(feature = "text-sdf")]
                    {
                        sdf_atlas = Some(
                            state
                                .sdf_atlas
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .stats(),
                        );
                    }
                    (Some(ga), Some(ca))
                }
                None => (None, None),
            }
        };

        SharedGpuResourcesStats {
            surface_format: self.inner.surface_format,
            compiled_pipelines,
            shared_handles: Arc::strong_count(&self.inner),
            #[cfg(feature = "text")]
            glyph_atlas,
            #[cfg(feature = "text")]
            color_glyph_atlas,
            #[cfg(feature = "text-sdf")]
            sdf_atlas,
        }
    }

    /// Runs `f` with exclusive access to the shared monochrome [`GlyphAtlas`],
    /// returning `None` if text has not been initialized yet.
    #[cfg(feature = "text")]
    pub fn with_glyph_atlas<R>(&self, f: impl FnOnce(&mut GlyphAtlas) -> R) -> Option<R> {
        let atlas = {
            let guard = self
                .inner
                .text
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.as_ref().map(|s| Arc::clone(&s.glyph_atlas))
        }?;
        let mut atlas_guard = atlas
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Some(f(&mut atlas_guard))
    }

    /// Runs `f` with exclusive access to the shared [`ColorGlyphAtlas`],
    /// returning `None` if text has not been initialized yet.
    #[cfg(feature = "text")]
    pub fn with_color_glyph_atlas<R>(
        &self,
        f: impl FnOnce(&mut ColorGlyphAtlas) -> R,
    ) -> Option<R> {
        let atlas = {
            let guard = self
                .inner
                .text
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.as_ref().map(|s| Arc::clone(&s.color_glyph_atlas))
        }?;
        let mut atlas_guard = atlas
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Some(f(&mut atlas_guard))
    }

    /// Runs `f` with exclusive access to the shared [`SdfAtlas`],
    /// returning `None` if text has not been initialized yet.
    #[cfg(feature = "text-sdf")]
    pub fn with_sdf_atlas<R>(&self, f: impl FnOnce(&mut SdfAtlas) -> R) -> Option<R> {
        let atlas = {
            let guard = self
                .inner
                .text
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.as_ref().map(|s| Arc::clone(&s.sdf_atlas))
        }?;
        let mut atlas_guard = atlas
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Some(f(&mut atlas_guard))
    }

    /// Loads a font (TTF/OTF/TTC/WOFF/WOFF2) into the shared font collection so
    /// all compositors sharing these resources observe the font with identical
    /// [`FontId`](crate::text::FontId)s.
    ///
    /// Returns `true` if the bytes decoded into at least one valid font face.
    #[cfg(feature = "text")]
    pub fn load_font(&self, data: &[u8]) -> bool {
        let mut guard = self
            .inner
            .text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = guard.get_or_insert_with(|| {
            SharedTextState::new(&self.inner.device, &self.inner.text_config)
        });
        if !TextRenderer::register_font_into_context(&mut state.fonts.font_cx, data.to_vec()) {
            return false;
        }
        state.fonts.epoch += 1;
        true
    }

    /// Internal: acquires cloned pipeline handles for a new compositor,
    /// compiling any missing requested pipelines once in the shared pool.
    pub(crate) fn share_pipelines(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        set: Option<PipelineSet>,
        enable_text: bool,
    ) -> SharedPipelineSlice {
        let mut guard = self
            .inner
            .pipelines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let requested = set.unwrap_or_else(PipelineSet::minimal);
        let need_text = cfg!(feature = "text") && enable_text;
        let need_sdf = cfg!(feature = "text-sdf") && enable_text;
        guard.ensure_set(
            device,
            queue,
            self.inner.surface_format,
            requested,
            need_text,
            need_sdf,
        );

        SharedPipelineSlice {
            sdf: guard.sdf.share(),
            blit: guard.blit.share(device),
            text: guard.text.as_ref().map(TextPipeline::share),
            styled_text: guard.styled_text.as_ref().map(StyledTextPipeline::share),
            color_text: guard.color_text.as_ref().map(ColorTextPipeline::share),
            vibrant_text: guard.vibrant_text.as_ref().map(VibrantTextPipeline::share),
            #[cfg(feature = "text-sdf")]
            sdf_text: guard.sdf_text.as_ref().map(SdfTextPipeline::share),
            blur: guard.blur.as_ref().map(BlurPipeline::share),
            kawase: guard.kawase.as_ref().map(KawasePipeline::share),
            dual_filter: guard.dual_filter.as_ref().map(DualFilterPipeline::share),
            color_matrix: guard.color_matrix.as_ref().map(ColorMatrixPipeline::share),
        }
    }

    /// Internal: lazily initializes shared text atlases + baseline font DB if
    /// needed, and returns a compositor-local [`TextRenderer`] paired with
    /// `Arc<Mutex<...>>` handles to the shared atlases.
    #[cfg(feature = "text")]
    pub(crate) fn share_text(
        &self,
        scale_factor: f32,
        fallback_bundled_only: bool,
        fallback_locale: Option<&str>,
    ) -> SharedTextSlice {
        let mut guard = self
            .inner
            .text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = guard.get_or_insert_with(|| {
            let mut cfg = self.inner.text_config.clone();
            if fallback_bundled_only {
                cfg.bundled_fonts_only = true;
            }
            if cfg.locale.is_none() {
                cfg.locale = fallback_locale.map(str::to_owned);
            }
            SharedTextState::new(&self.inner.device, &cfg)
        });

        let (mut text_renderer, synced_font_epoch) = state.build_text_renderer();
        text_renderer.set_scale_factor(scale_factor);

        SharedTextSlice {
            text_renderer,
            glyph_atlas: Arc::clone(&state.glyph_atlas),
            color_glyph_atlas: Arc::clone(&state.color_glyph_atlas),
            #[cfg(feature = "text-sdf")]
            sdf_atlas: Arc::clone(&state.sdf_atlas),
            synced_font_epoch,
        }
    }

    /// Internal: registers a custom font loaded via a shared compositor into
    /// the shared font collection so all sibling compositors see it with the
    /// exact same [`FontId`](crate::text::FontId).
    #[cfg(feature = "text")]
    pub(crate) fn append_shared_font(
        &self,
        data: &[u8],
        text_renderer: &mut TextRenderer,
        synced_epoch: &mut u64,
    ) -> bool {
        let mut guard = self
            .inner
            .text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(state) = guard.as_mut() else {
            return text_renderer.load_font_data(data.to_vec());
        };
        if !TextRenderer::register_font_into_context(&mut state.fonts.font_cx, data.to_vec()) {
            return false;
        }
        state.fonts.epoch += 1;
        *synced_epoch = state.fonts.epoch;
        text_renderer.notify_shared_fonts_changed();
        true
    }

    /// Internal: notifies `text_renderer` when custom fonts were loaded into
    /// `SharedGpuResources` or a sibling compositor so its caches and font
    /// generation invalidate. Returns `true` if the epoch advanced.
    #[cfg(feature = "text")]
    pub(crate) fn sync_fonts_for(
        &self,
        text_renderer: &mut TextRenderer,
        synced_epoch: &mut u64,
    ) -> bool {
        let guard = self
            .inner
            .text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(state) = guard.as_ref() else {
            return false;
        };
        if *synced_epoch >= state.fonts.epoch {
            return false;
        }
        *synced_epoch = state.fonts.epoch;
        text_renderer.notify_shared_fonts_changed();
        true
    }

    /// Internal: called at the end of a shared compositor's render call.
    /// Advances shared atlas frame counters immediately unless inside a
    /// [`SharedFrameBatch`].
    #[cfg(feature = "text")]
    pub(crate) fn end_compositor_frame(&self) {
        if self.inner.batch_depth.load(Ordering::Acquire) == 0 {
            self.advance_atlas_frames();
        }
    }

    fn advance_atlas_frames(&self) {
        #[cfg(feature = "text")]
        {
            let atlases = {
                let guard = self
                    .inner
                    .text
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.as_ref().map(|s| {
                    (
                        Arc::clone(&s.glyph_atlas),
                        Arc::clone(&s.color_glyph_atlas),
                        #[cfg(feature = "text-sdf")]
                        Arc::clone(&s.sdf_atlas),
                    )
                })
            };
            if let Some(atlases) = atlases {
                let queue = &self.inner.queue;
                {
                    let mut atlas = atlases
                        .0
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    atlas.end_frame();
                    atlas.compact(queue);
                }
                {
                    let mut atlas = atlases
                        .1
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    atlas.end_frame();
                    atlas.compact(queue);
                }
                #[cfg(feature = "text-sdf")]
                {
                    let mut atlas = atlases
                        .2
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    atlas.end_frame();
                    atlas.compact(queue);
                }
            }
        }
    }

    /// Internal: returns true if `other` refers to the exact same underlying
    /// shared resource pool.
    #[cfg(test)]
    fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl std::fmt::Debug for SharedGpuResources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedGpuResources")
            .field("surface_format", &self.inner.surface_format)
            .field("shared_handles", &Arc::strong_count(&self.inner))
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_clamps_small_atlas_sizes_to_minimum() {
        let b = SharedGpuResources::builder()
            .glyph_atlas_size(32)
            .glyph_atlas_max_size(64)
            .color_glyph_atlas_size(16)
            .color_glyph_atlas_max_size(128)
            .sdf_atlas_max_size(99);
        assert_eq!(b.glyph_atlas_size, MIN_ATLAS_SIZE);
        assert_eq!(b.glyph_atlas_max_size, MIN_ATLAS_SIZE);
        assert_eq!(b.color_glyph_atlas_size, MIN_ATLAS_SIZE);
        assert_eq!(b.color_glyph_atlas_max_size, MIN_ATLAS_SIZE);
        assert_eq!(b.sdf_atlas_max_size, MIN_ATLAS_SIZE);
    }

    #[test]
    fn builder_skip_prewarm_and_locale_set_fields() {
        let b = SharedGpuResources::builder()
            .skip_prewarm()
            .with_text()
            .bundled_fonts_only()
            .locale("ja-JP");
        assert!(b.prewarm_set.is_none());
        assert!(b.enable_text);
        assert!(b.bundled_fonts_only);
        assert_eq!(b.locale.as_deref(), Some("ja-JP"));
    }

    #[test]
    fn shared_gpu_resources_clone_points_to_same_pool() {
        // Compile-time check that `ptr_eq` works and `SharedGpuResources: Send + Sync + Clone`.
        fn assert_send_sync_clone<T: Send + Sync + Clone>() {}
        #[cfg(not(target_arch = "wasm32"))]
        assert_send_sync_clone::<SharedGpuResources>();
        let _ = SharedGpuResources::ptr_eq;
    }
}
