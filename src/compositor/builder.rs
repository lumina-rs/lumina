//! Builder for configuring compositor initialization.
//!
//! Use [`CompositorBuilder`] when you need fine-grained control over
//! pipeline pre-warming, or when you want to defer compilation to a
//! loading screen.
//!
//! # Example
//!
//! ```ignore
//! use lumina::{Compositor, PipelineSet};
//!
//! // Simple usage - STANDARD pipelines pre-warmed automatically
//! let compositor = Compositor::new(&device, &queue, width, height, format, scale)?;
//!
//! // Advanced usage - defer pipeline compilation
//! let compositor = Compositor::builder()
//!     .size(width, height)
//!     .scale(scale)
//!     .skip_prewarm()
//!     .build(device.clone(), queue.clone(), format)?;
//!
//! // Later, during loading screen
//! compositor.prewarm_pipelines(PipelineSet::RICH)?;
//!
//! // Minimal footprint for embedded
//! let compositor = Compositor::builder()
//!     .size(800, 480)
//!     .scale(1.0)
//!     .prewarm(PipelineSet::MINIMAL)
//!     .build(device.clone(), queue.clone(), format)?;
//! ```

use crate::backend::pipelines::PipelineSet;
use crate::compositor::{Compositor, CompositorError};

/// Builder for configuring compositor initialization.
///
/// Create a builder using [`Compositor::builder()`], then configure it with
/// method chaining, and finally call [`build()`](Self::build) to create
/// the compositor.
///
/// # Defaults
///
/// - Size: 800x600
/// - Scale: 1.0
/// - Pre-warm: [`PipelineSet::standard()`]
///
/// # Example
///
/// ```ignore
/// let compositor = Compositor::builder()
///     .size(1920, 1080)
///     .scale(2.0)  // HiDPI
///     .prewarm(PipelineSet::RICH)
///     .build(device.clone(), queue.clone(), format)?;
/// ```
#[derive(Debug, Clone)]
pub struct CompositorBuilder {
    width: u32,
    height: u32,
    scale: f32,
    prewarm_set: Option<PipelineSet>,
    buffer_capacity: usize,
    max_backdrop_regions: Option<usize>,
    /// Whether to enable high-level text support.
    enable_text: bool,
    /// When true, initialize text with bundled fonts only (no system font scan).
    bundled_fonts_only: bool,
    /// BCP-47 shaping locale; `None` = platform default (system locale on
    /// native, `navigator.language` on WASM).
    locale: Option<String>,
    /// Whether raster glyphs are fitted to the pixel grid.
    #[cfg(feature = "text")]
    glyph_hinting: crate::text::GlyphHinting,
    #[cfg(feature = "text")]
    glyph_dilation: crate::text::GlyphDilation,
    #[cfg(feature = "text")]
    glyph_contrast: crate::text::GlyphContrast,
    /// The space glyph coverage is blended in.
    #[cfg(feature = "text")]
    text_blend_space: crate::backend::BlendSpace,
    /// Initial size of the glyph atlas (default 1024, auto-scaled to 2048 on HiDPI).
    glyph_atlas_size: u32,
    /// Whether the user explicitly set the glyph atlas size.
    glyph_atlas_size_explicit: bool,
    /// Maximum glyph atlas size for auto-growth (default 4096).
    glyph_atlas_max_size: u32,
    /// Maximum glyph atlas array pages (default 4).
    glyph_atlas_max_pages: u32,
    /// Initial size of the RGBA color glyph atlas (default 512).
    color_glyph_atlas_size: u32,
    /// Maximum RGBA color glyph atlas size for auto-growth (default 2048).
    color_glyph_atlas_max_size: u32,
    /// Maximum RGBA color glyph atlas array pages (default 4).
    color_glyph_atlas_max_pages: u32,
    /// Maximum SDF atlas size for auto-growth (default 4096).
    sdf_atlas_max_size: u32,
    /// Maximum SDF atlas array pages (default 2).
    sdf_atlas_max_pages: u32,
    /// Whether to enable feedback effects (trails, tunnels, warp).
    enable_feedback: bool,
    /// Optional device-shared pipelines and glyph atlases.
    shared: Option<crate::compositor::SharedGpuResources>,
}

/// Default buffer capacity for quad instances (1024 quads)
const DEFAULT_BUFFER_CAPACITY: usize = 1024;

/// The smallest glyph or SDF atlas side a builder accepts, initial or
/// maximum; a smaller request is raised to it.
const MIN_ATLAS_SIZE: u32 = 256;

impl CompositorBuilder {
    /// Creates a new builder with default settings.
    ///
    /// Defaults:
    /// - Size: 800x600
    /// - Scale: 1.0
    /// - Pre-warm: [`PipelineSet::standard()`]
    /// - Buffer capacity: 1024 quads
    /// - Text: disabled (use `with_text()` to enable)
    /// - Glyph atlas size: 1024 (auto-doubled on HiDPI when scale >= 1.5)
    /// - Feedback: disabled (use `with_feedback()` to enable)
    pub fn new() -> Self {
        Self {
            width: 800,
            height: 600,
            scale: 1.0,
            prewarm_set: Some(PipelineSet::standard()),
            buffer_capacity: DEFAULT_BUFFER_CAPACITY,
            max_backdrop_regions: None,
            enable_text: false,
            bundled_fonts_only: false,
            locale: None,
            #[cfg(feature = "text")]
            glyph_hinting: crate::text::GlyphHinting::default(),
            #[cfg(feature = "text")]
            glyph_dilation: crate::text::GlyphDilation::default(),
            #[cfg(feature = "text")]
            glyph_contrast: crate::text::GlyphContrast::default(),
            #[cfg(feature = "text")]
            text_blend_space: crate::backend::BlendSpace::Srgb,
            glyph_atlas_size: 1024,
            glyph_atlas_size_explicit: false,
            glyph_atlas_max_size: crate::backend::PORTABLE_TEXTURE_LIMIT,
            glyph_atlas_max_pages: {
                #[cfg(feature = "text")]
                {
                    crate::text::GlyphAtlas::DEFAULT_MAX_PAGES
                }
                #[cfg(not(feature = "text"))]
                {
                    1
                }
            },
            color_glyph_atlas_size: {
                #[cfg(feature = "text")]
                {
                    crate::text::ColorGlyphAtlas::DEFAULT_SIZE
                }
                #[cfg(not(feature = "text"))]
                {
                    MIN_ATLAS_SIZE
                }
            },
            color_glyph_atlas_max_size: {
                #[cfg(feature = "text")]
                {
                    crate::text::ColorGlyphAtlas::DEFAULT_MAX_SIZE
                }
                #[cfg(not(feature = "text"))]
                {
                    MIN_ATLAS_SIZE
                }
            },
            color_glyph_atlas_max_pages: {
                #[cfg(feature = "text")]
                {
                    crate::text::ColorGlyphAtlas::DEFAULT_MAX_PAGES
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
                    crate::text::SdfAtlas::DEFAULT_MAX_PAGES
                }
                #[cfg(not(feature = "text-sdf"))]
                {
                    1
                }
            },
            enable_feedback: false,
            shared: None,
        }
    }

    /// Sets the viewport size in physical pixels.
    ///
    /// This should match `window.inner_size()`.
    #[must_use]
    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Sets the HiDPI scale factor.
    ///
    /// This should match `window.scale_factor()`:
    /// - 1.0 for standard displays
    /// - 2.0 for Retina/HiDPI displays
    #[must_use]
    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Specifies which pipelines to pre-warm during build.
    ///
    /// A pipeline outside the set is built by the first frame that needs it;
    /// prewarming it moves that cost to build time, so no frame waits on it.
    ///
    /// Use preset constructors like [`PipelineSet::standard()`] or build
    /// a custom set with [`PipelineSet::builder()`].
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Use a preset
    /// builder.prewarm(PipelineSet::RICH)
    ///
    /// // Custom set
    /// builder.prewarm(
    ///     PipelineSet::STANDARD
    ///         .with(Pipeline::Material)
    ///         .without(Pipeline::Kawase)
    /// )
    /// ```
    #[must_use]
    pub fn prewarm(mut self, set: PipelineSet) -> Self {
        self.prewarm_set = Some(set);
        self
    }

    /// Skips automatic pre-warming during build.
    ///
    /// Use this when you want to control pipeline compilation timing,
    /// such as during a loading screen. Call
    /// [`Compositor::prewarm_pipelines`] manually before first render.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create compositor without pre-warming
    /// let mut compositor = Compositor::builder()
    ///     .size(width, height)
    ///     .scale(scale)
    ///     .skip_prewarm()
    ///     .build(device.clone(), queue.clone(), format)?;
    ///
    /// // Later, during loading screen
    /// compositor.prewarm_pipelines(PipelineSet::RICH)?;
    /// ```
    #[must_use]
    pub fn skip_prewarm(mut self) -> Self {
        self.prewarm_set = None;
        self
    }

    /// Sets the instance buffer capacity (number of quads).
    ///
    /// The default is 1024 quads, which is sufficient for most UI. Increase
    /// this for applications that render many quads per frame (e.g., particle
    /// systems, data visualizations, benchmarks).
    ///
    /// # Memory Usage
    ///
    /// Each quad uses ~184 bytes. Examples:
    /// - 1,024 quads (default): ~184 KB
    /// - 10,000 quads: ~1.8 MB
    /// - 100,000 quads: ~18 MB
    ///
    /// For embedded devices with limited memory, consider using a smaller
    /// capacity and batching renders if needed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Benchmark with 10K+ quads
    /// let compositor = Compositor::builder()
    ///     .size(width, height)
    ///     .buffer_capacity(100_000)
    ///     .build(device.clone(), queue.clone(), format)?;
    /// ```
    #[must_use]
    pub fn buffer_capacity(mut self, capacity: usize) -> Self {
        self.buffer_capacity = capacity;
        self
    }

    /// Sets the maximum number of simultaneous backdrop blur regions.
    ///
    /// Each backdrop region (frosted glass panel, vibrancy effect, etc.) requires
    /// its own blur texture pair to prevent bleeding artifacts at boundaries.
    /// The default is 8 regions, which is sufficient for most UIs.
    ///
    /// Increase this for applications with many simultaneous glass panels
    /// (e.g., material galleries, complex dashboards with multiple blur regions).
    ///
    /// Frames that ask for more regions than this do not fail — the regions past
    /// the budget render without their blur, keeping their quad's own shape and
    /// border (see [`Compositor::set_max_backdrop_regions`]).
    ///
    /// # Limits
    ///
    /// Clamped to `1..=`[`MAX_REGIONS_LIMIT`](crate::compositor::MAX_REGIONS_LIMIT) (16).
    /// Default: 8 (covers a typical desktop screen of simultaneous blur surfaces).
    ///
    /// # Memory Usage
    ///
    /// Each region uses a pair of blur textures at downsampled resolution.
    /// At 1080p with 0.5x downsample: ~2MB per region.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Material gallery with many glass panels
    /// let compositor = Compositor::builder()
    ///     .size(width, height)
    ///     .max_backdrop_regions(16)
    ///     .build(device.clone(), queue.clone(), format)?;
    /// ```
    #[must_use]
    pub fn max_backdrop_regions(mut self, max_regions: usize) -> Self {
        self.max_backdrop_regions = Some(crate::compositor::clamp_max_regions(max_regions));
        self
    }

    /// Enables high-level text rendering support.
    ///
    /// When enabled, you can use `compositor.text("Hello").at(x, y).queue()`
    /// and text will be automatically rendered when `render()` is called.
    ///
    /// This initializes a [`TextRenderer`], [`GlyphAtlas`], and text instance buffer
    /// internally. The text renderer will use the same scale factor as the compositor.
    ///
    /// If you need manual control (e.g., sharing TextRenderer with a game engine),
    /// leave this disabled and use [`Compositor::render_text()`] directly.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let compositor = Compositor::builder()
    ///     .size(width, height)
    ///     .scale(scale)
    ///     .with_text()  // Enable high-level text API
    ///     .build(device.clone(), queue.clone(), format)?;
    ///
    /// // Now you can queue text
    /// compositor.text("Hello, World!")
    ///     .at(10.0, 10.0)
    ///     .size(24.0)
    ///     .color(Color::WHITE)
    ///     .queue();
    ///
    /// compositor.render(...)?;  // Text is rendered automatically
    /// ```
    ///
    /// [`TextRenderer`]: crate::text::TextRenderer
    /// [`GlyphAtlas`]: crate::text::GlyphAtlas
    #[must_use]
    pub fn with_text(mut self) -> Self {
        self.enable_text = true;
        self
    }

    /// Initializes the text renderer with bundled fonts only, skipping the
    /// system font directory scan.
    ///
    /// Only has effect together with [`with_text()`](Self::with_text). Falls
    /// back to system fonts when the `default-fonts` feature is disabled.
    #[must_use]
    pub fn bundled_fonts_only(mut self) -> Self {
        self.bundled_fonts_only = true;
        self
    }

    /// Sets the BCP-47 text shaping locale (e.g. `"ja-JP"`, `"zh-CN"`).
    ///
    /// The locale affects locale-sensitive shaping — most visibly Han
    /// unification, where the same codepoint renders with different strokes
    /// for Chinese, Japanese, and Korean. It also tells font fallback which
    /// CJK font family to prefer.
    ///
    /// Defaults to the system locale on native platforms and the browser's
    /// `navigator.language` on WASM. Only has effect together with
    /// [`with_text()`](Self::with_text); the locale is fixed for the
    /// compositor's lifetime.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Japanese app — CJK codepoints get Japanese glyph variants
    /// let compositor = Compositor::builder()
    ///     .with_text()
    ///     .locale("ja-JP")
    ///     .build(device, queue, format)?;
    /// ```
    #[must_use]
    pub fn locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }

    /// Sets the glyph atlas size for text rendering.
    ///
    /// The atlas is a square texture that caches rasterized glyphs. Larger sizes
    /// can cache more glyphs but use more VRAM.
    ///
    /// Default is 1024x1024 (~1MB for R8 format), automatically doubled to
    /// 2048x2048 (~4MB) on HiDPI displays (scale >= 1.5) since retina glyphs
    /// occupy ~4x the atlas area. Calling this method overrides the auto-scaling
    /// and uses the exact size you specify.
    ///
    /// This only has effect if [`with_text()`](Self::with_text) is also called.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Large atlas for text-heavy application
    /// let compositor = Compositor::builder()
    ///     .size(width, height)
    ///     .with_text()
    ///     .glyph_atlas_size(2048)
    ///     .build(device.clone(), queue.clone(), format)?;
    /// ```
    #[must_use]
    pub fn glyph_atlas_size(mut self, size: u32) -> Self {
        self.glyph_atlas_size = size.max(MIN_ATLAS_SIZE);
        self.glyph_atlas_size_explicit = true;
        self
    }

    /// Sets the maximum glyph atlas size for auto-growth.
    ///
    /// The atlas starts at the initial size (see [`glyph_atlas_size()`](Self::glyph_atlas_size))
    /// and automatically doubles when full, up to this cap. Once at max size,
    /// it makes room by evicting its least recently used shelves.
    ///
    /// Default: 4096. Increase for apps with many simultaneous font sizes or
    /// large character sets (CJK, emoji). Decrease to limit GPU memory on
    /// constrained devices. Either way the atlas stays within the device's 2D
    /// texture limit, so a cap above it is clamped (4096 on Raspberry Pi).
    #[must_use]
    pub fn glyph_atlas_max_size(mut self, max_size: u32) -> Self {
        self.glyph_atlas_max_size = max_size.max(MIN_ATLAS_SIZE);
        self
    }

    /// Sets the maximum glyph atlas array pages (default 4, clamped to at least
    /// 1 and at most `device.limits().max_texture_array_layers`).
    #[must_use]
    pub fn glyph_atlas_max_pages(mut self, max_pages: u32) -> Self {
        self.glyph_atlas_max_pages = max_pages.max(1);
        self
    }

    /// Sets the initial size of the RGBA color glyph atlas (default 512).
    ///
    /// The backing texture allocates lazily on the first color glyph.
    #[must_use]
    pub fn color_glyph_atlas_size(mut self, size: u32) -> Self {
        self.color_glyph_atlas_size = size.max(MIN_ATLAS_SIZE);
        self
    }

    /// Sets the maximum RGBA color glyph atlas size for auto-growth (default 2048).
    #[must_use]
    pub fn color_glyph_atlas_max_size(mut self, max_size: u32) -> Self {
        self.color_glyph_atlas_max_size = max_size.max(MIN_ATLAS_SIZE);
        self
    }

    /// Sets the maximum RGBA color glyph atlas array pages (default 4, clamped
    /// to `1..=device.limits().max_texture_array_layers`).
    #[must_use]
    pub fn color_glyph_atlas_max_pages(mut self, max_pages: u32) -> Self {
        self.color_glyph_atlas_max_pages = max_pages.max(1);
        self
    }

    /// Sets the maximum SDF atlas size for auto-growth.
    ///
    /// Same as [`glyph_atlas_max_size()`](Self::glyph_atlas_max_size) but for
    /// the SDF text atlas. Default: 4096.
    #[must_use]
    pub fn sdf_atlas_max_size(mut self, max_size: u32) -> Self {
        self.sdf_atlas_max_size = max_size.max(MIN_ATLAS_SIZE);
        self
    }

    /// Sets the maximum SDF atlas array pages (default 2, clamped to
    /// `1..=device.limits().max_texture_array_layers`).
    #[must_use]
    pub fn sdf_atlas_max_pages(mut self, max_pages: u32) -> Self {
        self.sdf_atlas_max_pages = max_pages.max(1);
        self
    }

    /// Sets whether raster glyphs are fitted to the pixel grid. Default:
    /// [`GlyphHinting::Hinted`](crate::text::GlyphHinting::Hinted).
    #[cfg(feature = "text")]
    #[must_use]
    pub fn glyph_hinting(mut self, hinting: crate::text::GlyphHinting) -> Self {
        self.glyph_hinting = hinting;
        self
    }

    /// Sets whether glyphs are drawn heavier than their outlines. Default:
    /// [`GlyphDilation::Undilated`](crate::text::GlyphDilation::Undilated).
    #[cfg(feature = "text")]
    #[must_use]
    pub fn glyph_dilation(mut self, dilation: crate::text::GlyphDilation) -> Self {
        self.glyph_dilation = dilation;
        self
    }

    /// Sets the platform contrast curve applied to glyph coverage, as
    /// [`Compositor::set_glyph_contrast`] does. Default:
    /// [`GlyphContrast::Unadjusted`](crate::text::GlyphContrast::Unadjusted).
    #[cfg(feature = "text")]
    #[must_use]
    pub fn glyph_contrast(mut self, contrast: crate::text::GlyphContrast) -> Self {
        self.glyph_contrast = contrast;
        self
    }

    /// Sets the space glyph coverage is blended in, as
    /// [`Compositor::set_text_blend_space`] does. Default:
    /// [`BlendSpace::Srgb`](crate::backend::BlendSpace::Srgb).
    #[cfg(feature = "text")]
    #[must_use]
    pub fn text_blend_space(mut self, space: crate::backend::BlendSpace) -> Self {
        self.text_blend_space = space;
        self
    }

    /// Builds the feedback pipeline and its textures with the compositor, so
    /// the first `compositor.enable_feedback(config)` does not wait on them
    /// (it builds them otherwise). Feedback is a render-to-texture effect:
    ///
    /// - **Trails**: Previous frames fade gradually, leaving ghost images
    /// - **Tunnels**: Zoom and rotation create infinite tunnel effects
    /// - **Warp**: Radial, swirl, and wave distortions
    ///
    /// This allocates two feedback textures at the surface resolution for
    /// ping-pong rendering. Memory usage: ~8MB at 1080p (2x RGBA textures).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let compositor = Compositor::builder()
    ///     .size(width, height)
    ///     .with_feedback()  // Build the feedback pipeline + textures now
    ///     .build(device.clone(), queue.clone(), format)?;
    ///
    /// // Enable feedback with tunnel effect
    /// compositor.enable_feedback(FeedbackConfig::tunnel());
    ///
    /// // Later, disable feedback
    /// compositor.disable_feedback();
    /// ```
    #[must_use]
    pub fn with_feedback(mut self) -> Self {
        self.enable_feedback = true;
        self
    }

    /// Returns whether feedback support will be enabled.
    pub fn feedback_enabled(&self) -> bool {
        self.enable_feedback
    }

    /// Attaches a [`SharedGpuResources`](crate::compositor::SharedGpuResources)
    /// pool so this compositor reuses compiled pipelines, glyph atlases, and
    /// the baseline font database instead of allocating its own.
    ///
    /// Sharing is opt-in and explicit: `resources.surface_format()` must match
    /// the `surface_format` passed to [`build`](Self::build), or `build`
    /// returns [`CompositorError::IncompatibleSharedFormat`].
    #[must_use]
    pub fn shared(mut self, resources: &crate::compositor::SharedGpuResources) -> Self {
        self.shared = Some(resources.clone());
        self
    }

    /// Builds the compositor with the configured settings.
    ///
    /// This compiles the specified pipelines (unless [`skip_prewarm()`](Self::skip_prewarm)
    /// was called) and initializes all GPU resources. The device and queue are stored
    /// internally for features like text rendering that need them later.
    ///
    /// # Arguments
    ///
    /// - `device`: WGPU device for GPU resource creation (stored for later use)
    /// - `queue`: WGPU queue for initial buffer uploads (stored for later use)
    /// - `surface_format`: Texture format for render targets (from surface capabilities)
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::PipelineCompilationFailed`] if any pipeline
    /// fails to compile (usually indicates a GPU driver issue).
    pub fn build(
        self,
        device: std::sync::Arc<wgpu::Device>,
        queue: std::sync::Arc<wgpu::Queue>,
        surface_format: wgpu::TextureFormat,
    ) -> Result<Compositor, CompositorError> {
        self.build_with_text_renderer(
            device,
            queue,
            surface_format,
            #[cfg(feature = "text")]
            None,
        )
    }

    pub(crate) fn build_with_text_renderer(
        self,
        device: std::sync::Arc<wgpu::Device>,
        queue: std::sync::Arc<wgpu::Queue>,
        surface_format: wgpu::TextureFormat,
        #[cfg(feature = "text")] prebuilt_text_renderer: Option<crate::text::TextRenderer>,
    ) -> Result<Compositor, CompositorError> {
        let glyph_atlas_size = self.effective_glyph_atlas_size();

        #[cfg_attr(not(feature = "text"), allow(unused_mut))]
        let mut compositor = Compositor::new_with_options(
            device,
            queue,
            self.width,
            self.height,
            surface_format,
            self.scale,
            self.prewarm_set,
            self.buffer_capacity,
            self.max_backdrop_regions,
            self.enable_text,
            self.bundled_fonts_only,
            self.locale.as_deref(),
            glyph_atlas_size,
            self.glyph_atlas_max_size,
            self.glyph_atlas_max_pages,
            self.color_glyph_atlas_size,
            self.color_glyph_atlas_max_size,
            self.color_glyph_atlas_max_pages,
            self.sdf_atlas_max_size,
            self.sdf_atlas_max_pages,
            self.enable_feedback,
            self.shared,
            #[cfg(feature = "text")]
            prebuilt_text_renderer,
        )?;
        #[cfg(feature = "text")]
        {
            compositor.set_glyph_hinting(self.glyph_hinting);
            compositor.set_glyph_dilation(self.glyph_dilation);
            compositor.set_glyph_contrast(self.glyph_contrast);
            compositor.set_text_blend_space(self.text_blend_space);
        }

        Ok(compositor)
    }

    /// Returns whether text support will be enabled.
    pub fn text_enabled(&self) -> bool {
        self.enable_text
    }

    /// Returns the effective glyph atlas size after auto-scaling.
    ///
    /// This is the size that will actually be used when [`build()`](Self::build)
    /// is called. If no explicit size was set via [`glyph_atlas_size()`](Self::glyph_atlas_size),
    /// the default (1024) is automatically doubled on HiDPI (scale >= 1.5).
    pub fn effective_glyph_atlas_size(&self) -> u32 {
        if !self.glyph_atlas_size_explicit && self.scale >= 1.5 {
            self.glyph_atlas_size * 2
        } else {
            self.glyph_atlas_size
        }
    }
}

impl Default for CompositorBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_defaults() {
        let builder = CompositorBuilder::new();
        assert_eq!(builder.width, 800);
        assert_eq!(builder.height, 600);
        assert_eq!(builder.scale, 1.0);
        assert!(builder.prewarm_set.is_some());
    }

    #[test]
    fn builder_size() {
        let builder = CompositorBuilder::new().size(1920, 1080);
        assert_eq!(builder.width, 1920);
        assert_eq!(builder.height, 1080);
    }

    #[test]
    fn builder_scale() {
        let builder = CompositorBuilder::new().scale(2.0);
        assert_eq!(builder.scale, 2.0);
    }

    #[test]
    fn builder_prewarm() {
        let builder = CompositorBuilder::new().prewarm(PipelineSet::minimal());
        assert!(builder.prewarm_set.is_some());
        assert_eq!(builder.prewarm_set.unwrap().len(), 1);
    }

    #[test]
    fn builder_skip_prewarm() {
        let builder = CompositorBuilder::new().skip_prewarm();
        assert!(builder.prewarm_set.is_none());
    }

    #[test]
    fn builder_chaining() {
        let builder = CompositorBuilder::new()
            .size(1920, 1080)
            .scale(2.0)
            .prewarm(PipelineSet::rich());

        assert_eq!(builder.width, 1920);
        assert_eq!(builder.height, 1080);
        assert_eq!(builder.scale, 2.0);
        assert!(builder.prewarm_set.is_some());
    }

    #[test]
    fn builder_max_backdrop_regions() {
        let builder = CompositorBuilder::new().max_backdrop_regions(12);
        assert_eq!(builder.max_backdrop_regions, Some(12));
    }

    #[test]
    fn builder_max_backdrop_regions_clamped_min() {
        let builder = CompositorBuilder::new().max_backdrop_regions(0);
        assert_eq!(builder.max_backdrop_regions, Some(1)); // Clamped to min
    }

    #[test]
    fn builder_max_backdrop_regions_clamped_max() {
        let builder = CompositorBuilder::new().max_backdrop_regions(100);
        assert_eq!(
            builder.max_backdrop_regions,
            Some(crate::compositor::MAX_REGIONS_LIMIT)
        );
    }

    #[test]
    fn builder_defaults_no_max_backdrop_regions() {
        let builder = CompositorBuilder::new();
        assert!(builder.max_backdrop_regions.is_none());
    }

    // ========================================================================
    // High-Level Text API Builder Tests
    // ========================================================================

    #[test]
    fn builder_text_disabled_by_default() {
        let builder = CompositorBuilder::new();
        assert!(!builder.enable_text);
        assert!(!builder.text_enabled());
    }

    #[test]
    fn builder_with_text_enables_text() {
        let builder = CompositorBuilder::new().with_text();
        assert!(builder.enable_text);
        assert!(builder.text_enabled());
    }

    #[test]
    fn builder_locale_defaults_to_platform() {
        let builder = CompositorBuilder::new();
        assert!(builder.locale.is_none());
    }

    #[test]
    fn builder_locale_stores_value() {
        let builder = CompositorBuilder::new().locale("zh-CN");
        assert_eq!(builder.locale.as_deref(), Some("zh-CN"));
    }

    #[test]
    fn builder_default_glyph_atlas_size() {
        let builder = CompositorBuilder::new();
        assert_eq!(builder.glyph_atlas_size, 1024);
    }

    #[test]
    fn builder_glyph_atlas_size_sets_value() {
        let builder = CompositorBuilder::new().glyph_atlas_size(2048);
        assert_eq!(builder.glyph_atlas_size, 2048);
    }

    #[test]
    fn builder_glyph_atlas_size_clamped_min() {
        let builder = CompositorBuilder::new().glyph_atlas_size(100);
        assert_eq!(builder.glyph_atlas_size, 256); // Clamped to min
    }

    #[test]
    fn builder_glyph_atlas_auto_scales_on_hidpi() {
        let builder = CompositorBuilder::new().scale(2.0);
        assert_eq!(builder.effective_glyph_atlas_size(), 2048);
    }

    #[test]
    fn builder_glyph_atlas_no_auto_scale_at_1x() {
        let builder = CompositorBuilder::new().scale(1.0);
        assert_eq!(builder.effective_glyph_atlas_size(), 1024);
    }

    #[test]
    fn builder_glyph_atlas_auto_scales_at_threshold() {
        let builder = CompositorBuilder::new().scale(1.5);
        assert_eq!(builder.effective_glyph_atlas_size(), 2048);
    }

    #[test]
    fn builder_glyph_atlas_no_auto_scale_below_threshold() {
        let builder = CompositorBuilder::new().scale(1.25);
        assert_eq!(builder.effective_glyph_atlas_size(), 1024);
    }

    #[test]
    fn builder_glyph_atlas_explicit_overrides_auto_scale() {
        // Explicit size should be respected even on HiDPI
        let builder = CompositorBuilder::new().scale(2.0).glyph_atlas_size(512);
        assert_eq!(builder.effective_glyph_atlas_size(), 512);
    }

    #[test]
    fn builder_glyph_atlas_explicit_large_on_1x() {
        // User can request a large atlas on 1x without auto-scaling interfering
        let builder = CompositorBuilder::new().scale(1.0).glyph_atlas_size(4096);
        assert_eq!(builder.effective_glyph_atlas_size(), 4096);
    }

    #[test]
    fn builder_text_chaining() {
        let builder = CompositorBuilder::new()
            .size(1920, 1080)
            .scale(2.0)
            .with_text()
            .glyph_atlas_size(2048);

        assert_eq!(builder.width, 1920);
        assert_eq!(builder.height, 1080);
        assert_eq!(builder.scale, 2.0);
        assert!(builder.text_enabled());
        assert_eq!(builder.glyph_atlas_size, 2048);
    }

    // ========================================================================
    // Atlas Max Size Builder Tests
    // ========================================================================

    #[test]
    fn builder_default_glyph_atlas_max_size() {
        let builder = CompositorBuilder::new();
        assert_eq!(builder.glyph_atlas_max_size, 4096);
    }

    #[test]
    fn builder_glyph_atlas_max_size_sets_value() {
        let builder = CompositorBuilder::new().glyph_atlas_max_size(8192);
        assert_eq!(builder.glyph_atlas_max_size, 8192);
    }

    #[test]
    fn builder_glyph_atlas_max_size_clamped_min() {
        let builder = CompositorBuilder::new().glyph_atlas_max_size(100);
        assert_eq!(builder.glyph_atlas_max_size, 256);
    }

    #[test]
    fn builder_default_sdf_atlas_max_size() {
        let builder = CompositorBuilder::new();
        assert_eq!(builder.sdf_atlas_max_size, 4096);
    }

    #[test]
    fn builder_sdf_atlas_max_size_sets_value() {
        let builder = CompositorBuilder::new().sdf_atlas_max_size(8192);
        assert_eq!(builder.sdf_atlas_max_size, 8192);
    }

    #[test]
    fn builder_sdf_atlas_max_size_clamped_min() {
        let builder = CompositorBuilder::new().sdf_atlas_max_size(128);
        assert_eq!(builder.sdf_atlas_max_size, 256);
    }

    // ========================================================================
    // Feedback Builder Tests
    // ========================================================================

    #[test]
    fn builder_feedback_disabled_by_default() {
        let builder = CompositorBuilder::new();
        assert!(!builder.enable_feedback);
        assert!(!builder.feedback_enabled());
    }

    #[test]
    fn builder_with_feedback_enables_feedback() {
        let builder = CompositorBuilder::new().with_feedback();
        assert!(builder.enable_feedback);
        assert!(builder.feedback_enabled());
    }

    #[test]
    fn builder_feedback_chaining() {
        let builder = CompositorBuilder::new()
            .size(1920, 1080)
            .scale(2.0)
            .with_feedback()
            .with_text();

        assert_eq!(builder.width, 1920);
        assert_eq!(builder.height, 1080);
        assert_eq!(builder.scale, 2.0);
        assert!(builder.feedback_enabled());
        assert!(builder.text_enabled());
    }

    #[test]
    fn builder_feedback_with_prewarm() {
        let builder = CompositorBuilder::new()
            .with_feedback()
            .prewarm(PipelineSet::rich());

        assert!(builder.feedback_enabled());
        assert!(builder.prewarm_set.is_some());
    }
}
