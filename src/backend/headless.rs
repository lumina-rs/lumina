//! Headless rendering context for testing and PNG output.
//!
//! This module provides GPU rendering without a window surface,
//! primarily for golden image tests and CI pipelines.
//!
//! # Example
//!
//! ```ignore
//! use lumina::{HeadlessConfig, HeadlessContext, Quad, Color};
//!
//! let config = HeadlessConfig::new(400, 300);
//! let mut ctx = pollster::block_on(HeadlessContext::new(config))?;
//!
//! // Create quads using the compositor (materials are auto-registered)
//! let instances = vec![
//!     Quad::new()
//!         .at(50.0, 50.0)
//!         .size(100.0, 100.0)
//!         .color(Color::RED)
//!         .shadow(8.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
//!         .to_instance(ctx.compositor_mut()),
//! ];
//!
//! ctx.render(&instances, wgpu::Color::WHITE);
//! ctx.save_png("output.png")?;
//! ```

#[cfg(feature = "png")]
use std::path::{Path, PathBuf};

use super::frame_scene::{ClippedTree, FrameScene, SceneTarget, release_frame_targets};
use crate::api::Quad;
use crate::backend::buffers::QuadInstance;
use crate::backend::pipelines::{Pipeline, PipelineSet};
use crate::backend::readback::TextureReadback;
use crate::backend::render_targets::RenderTarget;
use crate::backend::textures::TextureManager;
use crate::compositor::{
    Compositor, CompositorBuilder, Degraded, DropPolicy, Dropped, FidelityReport,
};
use crate::layout::{InteractionContext, PositionedText, ViewTree};

/// Which GPU a [`HeadlessContext`] renders on.
///
/// Adapter choice is pinned so the same machine renders the same way on every
/// run: the candidates are enumerated and ranked, never taken as "whatever the
/// driver offered first". The choice is logged at `info` and available through
/// [`HeadlessContext::adapter_info`], so a golden mismatch can always be tied
/// to the GPU that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HeadlessAdapter {
    /// The adapter the windowed [`Renderer`](crate::backend::Renderer) would
    /// pick: a discrete GPU on a primary backend (Vulkan, Metal, DX12) first,
    /// then integrated, virtual, and CPU adapters, with OpenGL as the last
    /// resort. Ties break on the adapter name.
    Primary,
    /// A CPU/software adapter (lavapipe, SwiftShader) when one exists, else
    /// the same ranking as [`Primary`](Self::Primary). For CI runners without
    /// a GPU.
    Software,
    /// The adapter whose name contains this text, case-insensitively
    /// (`"RADV"`, `"NVIDIA"`, `"Apple M2"`). Construction fails, naming the
    /// adapters present, when nothing matches.
    Named(String),
}

impl HeadlessAdapter {
    /// Environment variable that overrides the default choice with a
    /// [`Named`](Self::Named) match, e.g. `LUMINA_ADAPTER=RADV`.
    pub const ENV: &'static str = "LUMINA_ADAPTER";

    /// [`Named`](Self::Named) from [`ENV`](Self::ENV) when it is set and
    /// non-empty, otherwise [`Primary`](Self::Primary).
    pub fn from_env() -> Self {
        Self::from_env_value(std::env::var(Self::ENV).ok().as_deref())
    }

    /// [`from_env`](Self::from_env) applied to an explicit value of
    /// [`ENV`](Self::ENV): a non-blank value names the adapter, anything
    /// else means [`Primary`](Self::Primary).
    pub fn from_env_value(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some(name) if !name.is_empty() => Self::Named(name.to_owned()),
            _ => Self::Primary,
        }
    }
}

/// Configuration for headless rendering.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct HeadlessConfig {
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
    /// Display scale factor (logical-to-physical pixel ratio). Defaults to `1.0`.
    pub scale_factor: f32,
    /// Which GPU to render on. Defaults to [`HeadlessAdapter::from_env`].
    pub adapter: HeadlessAdapter,
    /// Texture format (default: Rgba8UnormSrgb)
    pub format: wgpu::TextureFormat,
    /// Enable high-level text API
    pub with_text: bool,
    /// Initialize text with bundled fonts only, skipping system font scans.
    pub bundled_fonts_only: bool,
    /// Enable vibrant (backdrop-adaptive) text pipeline
    pub with_vibrant_text: bool,
    /// The glyph atlas's starting and largest side, in texels; `None` keeps
    /// [`CompositorBuilder`]'s. See [`glyph_atlas`](Self::glyph_atlas).
    pub glyph_atlas: Option<(u32, u32)>,
    /// Maximum array pages for the monochrome glyph atlas; `None` keeps the
    /// default (`GlyphAtlas::DEFAULT_MAX_PAGES`).
    pub glyph_atlas_max_pages: Option<u32>,
    /// The color glyph atlas's starting and largest side, in texels.
    pub color_glyph_atlas: Option<(u32, u32)>,
    /// Maximum array pages for the RGBA color glyph atlas.
    pub color_glyph_atlas_max_pages: Option<u32>,
    /// Maximum page side length for the SDF glyph atlas, in texels.
    pub sdf_atlas_max_size: Option<u32>,
    /// Maximum array pages for the SDF glyph atlas.
    pub sdf_atlas_max_pages: Option<u32>,
    /// The pipelines the compositor builds before its first frame; a frame
    /// builds any other it needs. See [`prewarm`](Self::prewarm).
    pub prewarm: PipelineSet,
    /// How many backdrop regions a frame blurs; `None` keeps
    /// [`CompositorBuilder`]'s. See
    /// [`max_backdrop_regions`](Self::max_backdrop_regions).
    pub max_backdrop_regions: Option<usize>,
    /// Whether raster glyphs are fitted to the pixel grid. See
    /// [`glyph_hinting`](Self::glyph_hinting).
    #[cfg(feature = "text")]
    pub glyph_hinting: crate::text::GlyphHinting,
    /// Whether glyphs are drawn heavier than their outlines. See
    /// [`glyph_dilation`](Self::glyph_dilation).
    #[cfg(feature = "text")]
    pub glyph_dilation: crate::text::GlyphDilation,
    /// Platform contrast curve applied to monochrome glyph coverage. See
    /// [`glyph_contrast`](Self::glyph_contrast).
    #[cfg(feature = "text")]
    pub glyph_contrast: crate::text::GlyphContrast,
    /// Compose into an `Rgba16Float` scene and resolve it (bloom, tone
    /// mapping) on readback for a display of this encoding, the way the
    /// windowed renderer presents.
    #[cfg(feature = "hdr")]
    pub hdr: Option<crate::api::DisplayEncoding>,
    /// Output color gamut for wide-gamut SDR headless rendering. Default:
    /// [`ColorGamut::Srgb`](crate::ColorGamut::Srgb).
    ///
    /// When set to [`ColorGamut::DisplayP3`](crate::ColorGamut::DisplayP3)
    /// (via [`display_p3`](Self::display_p3)), the compositor renders into an
    /// `Rgba16Float` intermediate and [`HeadlessContext::read_pixels`] resolves
    /// it through [`GamutResolvePipeline`](crate::backend::pipelines::GamutResolvePipeline),
    /// returning Display P3 encoded RGBA8 pixels.
    pub color_gamut: crate::api::ColorGamut,
    /// Return the pixels of a frame that dropped content instead of
    /// [`HeadlessError::ContentDropped`]. See
    /// [`report_dropped`](Self::report_dropped).
    pub report_dropped: bool,
    /// The longest side of a 2D texture the device allows, when lower than
    /// the adapter's. See [`max_texture_side`](Self::max_texture_side).
    pub max_texture_side: Option<u32>,
    /// The largest buffer the device allows, in bytes, when lower than the
    /// adapter's. See [`max_buffer_size`](Self::max_buffer_size).
    pub max_buffer_size: Option<u64>,
    /// The user's display preferences the context renders under: no
    /// preference anywhere unless set. See [`preferences`](Self::preferences).
    pub preferences: crate::SystemPreferences,
    /// Enable GPU pass timestamp queries on the headless device when the
    /// adapter supports [`wgpu::Features::TIMESTAMP_QUERY`]. Defaults to
    /// `false` so parallel headless test contexts do not exhaust
    /// system-wide Metal `MTLCounterSampleBuffer` quotas.
    #[cfg(feature = "gpu-profiler")]
    pub gpu_timestamps: bool,
}

impl Default for HeadlessConfig {
    fn default() -> Self {
        Self {
            width: 800,
            height: 600,
            scale_factor: 1.0,
            adapter: HeadlessAdapter::from_env(),
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            with_text: false,
            bundled_fonts_only: false,
            with_vibrant_text: false,
            glyph_atlas: None,
            glyph_atlas_max_pages: None,
            color_glyph_atlas: None,
            color_glyph_atlas_max_pages: None,
            sdf_atlas_max_size: None,
            sdf_atlas_max_pages: None,
            prewarm: PipelineSet::minimal(),
            max_backdrop_regions: None,
            #[cfg(feature = "text")]
            glyph_hinting: crate::text::GlyphHinting::default(),
            #[cfg(feature = "text")]
            glyph_dilation: crate::text::GlyphDilation::default(),
            #[cfg(feature = "text")]
            glyph_contrast: crate::text::GlyphContrast::default(),
            #[cfg(feature = "hdr")]
            hdr: None,
            color_gamut: crate::api::ColorGamut::Srgb,
            report_dropped: false,
            max_texture_side: None,
            max_buffer_size: None,
            preferences: crate::SystemPreferences::default(),
            #[cfg(feature = "gpu-profiler")]
            gpu_timestamps: false,
        }
    }
}

impl HeadlessConfig {
    /// Creates a new configuration with the given dimensions in physical pixels.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            ..Default::default()
        }
    }

    /// Creates a configuration sized to `width × height` physical pixels and
    /// carrying the headless-applicable settings of `config` (blend space,
    /// glyph atlas sizing, backdrop region budget, and text hinting/dilation).
    pub fn from_renderer_config(
        width: u32,
        height: u32,
        config: &crate::backend::RendererConfig,
    ) -> Self {
        let mut headless = Self::new(width, height).blend_space(config.blend_space);
        if config.color_gamut == crate::api::ColorGamut::DisplayP3 {
            headless = headless.display_p3();
        }
        if config.glyph_atlas_size.is_some() || config.glyph_atlas_max_size.is_some() {
            headless.glyph_atlas = Some((
                config.glyph_atlas_size.unwrap_or(1024),
                config
                    .glyph_atlas_max_size
                    .unwrap_or(crate::backend::PORTABLE_TEXTURE_LIMIT),
            ));
        }
        if let Some(max_regions) = config.max_backdrop_regions {
            headless.max_backdrop_regions = Some(max_regions);
        }
        #[cfg(feature = "text")]
        {
            headless.glyph_hinting = config
                .glyph_hinting
                .unwrap_or_else(crate::text::GlyphHinting::platform);
            headless.glyph_dilation = config
                .glyph_dilation
                .unwrap_or_else(crate::text::GlyphDilation::platform);
            headless.glyph_contrast = config
                .glyph_contrast
                .unwrap_or_else(crate::text::GlyphContrast::platform);
        }
        headless
    }

    /// Sets the display scale factor (logical-to-physical pixel ratio).
    ///
    /// Clamped above zero to prevent division by zero when computing logical
    /// dimensions.
    pub fn scale_factor(mut self, scale: f32) -> Self {
        self.scale_factor = scale.max(0.001);
        self
    }

    /// Selects the target texture format that composites in `space`:
    /// `Rgba8UnormSrgb` for [`BlendSpace::Linear`](crate::backend::BlendSpace::Linear),
    /// `Rgba8Unorm` for [`BlendSpace::Srgb`](crate::backend::BlendSpace::Srgb).
    pub fn blend_space(mut self, space: crate::backend::BlendSpace) -> Self {
        self.format = match space {
            crate::backend::BlendSpace::Linear => wgpu::TextureFormat::Rgba8UnormSrgb,
            crate::backend::BlendSpace::Srgb => wgpu::TextureFormat::Rgba8Unorm,
        };
        self
    }

    /// Pins the GPU this context renders on.
    pub fn adapter(mut self, adapter: HeadlessAdapter) -> Self {
        self.adapter = adapter;
        self
    }

    /// Renders on a CPU/software adapter when one exists
    /// ([`HeadlessAdapter::Software`]).
    pub fn software(self) -> Self {
        self.adapter(HeadlessAdapter::Software)
    }

    /// Renders the way the windowed [`Renderer`](crate::Renderer) does under
    /// the `hdr` feature: the scene composes into an `Rgba16Float`
    /// intermediate, and [`read_pixels`](HeadlessContext::read_pixels)
    /// resolves it — bloom, then tone mapping — to an sRGB display target.
    /// Configure both through
    /// [`hdr_resolve_mut`](HeadlessContext::hdr_resolve_mut).
    #[cfg(feature = "hdr")]
    pub fn hdr(mut self) -> Self {
        self.hdr = Some(crate::api::DisplayEncoding::Srgb);
        self.format = wgpu::TextureFormat::Rgba16Float;
        self
    }

    /// Like [`hdr`](Self::hdr), but resolves for an HDR10 display: readback
    /// returns the PQ-encoded BT.2020 signal the tonemap pass writes, held at
    /// 8 bits per channel, so goldens picture the code values a `Rgb10a2Unorm`
    /// surface would carry.
    #[cfg(feature = "hdr")]
    pub fn hdr10(mut self) -> Self {
        self.hdr = Some(crate::api::DisplayEncoding::Bt2100Pq);
        self.format = wgpu::TextureFormat::Rgba16Float;
        self
    }

    /// Renders the way a wide-gamut Display P3 SDR [`Renderer`](crate::Renderer)
    /// does: the scene composes into an `Rgba16Float` intermediate in linear
    /// extended sRGB, and [`read_pixels`](HeadlessContext::read_pixels) resolves
    /// it into Display P3 RGBA8 bytes (sRGB transfer, Display P3 primaries).
    ///
    /// Works with or without the `hdr` feature enabled.
    pub fn display_p3(mut self) -> Self {
        self.color_gamut = crate::api::ColorGamut::DisplayP3;
        self.format = wgpu::TextureFormat::Rgba16Float;
        self
    }

    /// Sets the texture format.
    pub fn format(mut self, format: wgpu::TextureFormat) -> Self {
        self.format = format;
        self
    }

    /// Renders on a device whose 2D textures are at most `side` texels a
    /// side, as a Raspberry Pi (4096) or a browser (8192) allows, so a test
    /// sees what such a device draws. wgpu enforces the limit, so a texture
    /// the frame sizes past it fails the test.
    pub fn max_texture_side(mut self, side: u32) -> Self {
        self.max_texture_side = Some(side);
        self
    }

    /// Renders on a device whose buffers, and so whose buffer bindings, are
    /// at most `bytes` long, so a test sees what a scene past one buffer
    /// draws without building one of 256 MiB. wgpu enforces the limit, so a
    /// buffer sized past it fails the test.
    pub fn max_buffer_size(mut self, bytes: u64) -> Self {
        self.max_buffer_size = Some(bytes);
        self
    }

    /// Enables the high-level text API.
    ///
    /// When enabled, you can use `ctx.compositor_mut().text("Hello").at(x, y).queue()`
    /// and text will be rendered automatically.
    ///
    /// Requires the `text` feature.
    pub fn with_text(mut self) -> Self {
        self.with_text = true;
        self
    }

    /// Initializes text with bundled fonts only, skipping the system font
    /// directory scan.
    ///
    /// Only has effect together with [`with_text`](Self::with_text).
    pub fn bundled_fonts_only(mut self) -> Self {
        self.bundled_fonts_only = true;
        self
    }

    /// Enables vibrant (backdrop-adaptive) text rendering.
    ///
    /// This also enables the standard text API. Vibrant text adapts its color
    /// based on the background luminance for adaptive contrast.
    pub fn with_vibrant_text(mut self) -> Self {
        self.with_text = true;
        self.with_vibrant_text = true;
        self
    }

    /// Starts the glyph atlas `size` texels a side and lets it grow to
    /// `max_size`, as [`CompositorBuilder::glyph_atlas_size`] and
    /// [`glyph_atlas_max_size`](CompositorBuilder::glyph_atlas_max_size) do.
    ///
    /// A small atlas puts a scene under atlas pressure with a few lines of
    /// text.
    pub fn glyph_atlas(mut self, size: u32, max_size: u32) -> Self {
        self.glyph_atlas = Some((size, max_size));
        self
    }

    /// Sets the maximum array pages for the monochrome glyph atlas, as
    /// [`CompositorBuilder::glyph_atlas_max_pages`] does.
    pub fn glyph_atlas_max_pages(mut self, max_pages: u32) -> Self {
        self.glyph_atlas_max_pages = Some(max_pages);
        self
    }

    /// Sets the starting and maximum side length for the RGBA color glyph
    /// atlas.
    pub fn color_glyph_atlas(mut self, size: u32, max_size: u32) -> Self {
        self.color_glyph_atlas = Some((size, max_size));
        self
    }

    /// Sets the maximum array pages for the RGBA color glyph atlas.
    pub fn color_glyph_atlas_max_pages(mut self, max_pages: u32) -> Self {
        self.color_glyph_atlas_max_pages = Some(max_pages);
        self
    }

    /// Sets the maximum page side length for the SDF glyph atlas.
    pub fn sdf_atlas_max_size(mut self, max_size: u32) -> Self {
        self.sdf_atlas_max_size = Some(max_size);
        self
    }

    /// Sets the maximum array pages for the SDF glyph atlas.
    pub fn sdf_atlas_max_pages(mut self, max_pages: u32) -> Self {
        self.sdf_atlas_max_pages = Some(max_pages);
        self
    }

    /// Builds `set`'s pipelines with the compositor, as
    /// [`CompositorBuilder::prewarm`] does, rather than in the first frame
    /// that needs each. The default is [`PipelineSet::minimal`]: a headless
    /// frame is usually read back, not watched, so nothing waits on the
    /// pipelines it builds; a context that drives a display prewarms what its
    /// scenes draw, so no frame does.
    pub fn prewarm(mut self, set: PipelineSet) -> Self {
        self.prewarm = set;
        self
    }

    /// Lets a frame blur up to `max_regions` backdrop regions, as
    /// [`CompositorBuilder::max_backdrop_regions`] does (clamped the same
    /// way).
    pub fn max_backdrop_regions(mut self, max_regions: usize) -> Self {
        self.max_backdrop_regions = Some(max_regions);
        self
    }

    /// Sets whether raster glyphs are fitted to the pixel grid, as
    /// [`CompositorBuilder::glyph_hinting`] does.
    #[cfg(feature = "text")]
    pub fn glyph_hinting(mut self, hinting: crate::text::GlyphHinting) -> Self {
        self.glyph_hinting = hinting;
        self
    }

    /// Sets whether glyphs are drawn heavier than their outlines, as
    /// [`CompositorBuilder::glyph_dilation`] does.
    #[cfg(feature = "text")]
    pub fn glyph_dilation(mut self, dilation: crate::text::GlyphDilation) -> Self {
        self.glyph_dilation = dilation;
        self
    }

    /// Sets the platform contrast curve applied to monochrome glyph coverage,
    /// as [`CompositorBuilder::glyph_contrast`] does.
    #[cfg(feature = "text")]
    pub fn glyph_contrast(mut self, contrast: crate::text::GlyphContrast) -> Self {
        self.glyph_contrast = contrast;
        self
    }

    /// Frames that drop content return their pixels anyway, with what they
    /// dropped in [`HeadlessContext::last_fidelity_report`] and a warning
    /// logged when a kind starts.
    ///
    /// For a context that drives a display (a DRM kiosk), where a frame with
    /// something missing beats no frame. Without it a headless frame is an
    /// image nobody watches, so content it could not draw is an error:
    /// [`HeadlessError::ContentDropped`].
    pub fn report_dropped(mut self) -> Self {
        self.report_dropped = true;
        self
    }

    /// Renders under `preferences`, as a [`Renderer`](crate::Renderer) under
    /// the same preferences would: trees this context lays out take their
    /// motion preference, and backdrops follow their transparency
    /// preference. A headless context never reads the machine's own, so a
    /// frame renders the same on every machine.
    pub fn preferences(mut self, preferences: crate::SystemPreferences) -> Self {
        self.preferences = preferences;
        self
    }

    /// Enables or disables GPU pass timestamp queries on the headless device
    /// when the adapter supports [`wgpu::Features::TIMESTAMP_QUERY`].
    #[cfg(feature = "gpu-profiler")]
    pub fn with_gpu_timestamps(mut self, enabled: bool) -> Self {
        self.gpu_timestamps = enabled;
        self
    }
}

/// Errors that can occur during headless rendering.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum HeadlessError {
    /// No GPU adapter is available at all
    #[error("no GPU adapter is available")]
    AdapterRequest,
    /// The configured size is larger than the device's textures.
    #[error(transparent)]
    OverDeviceLimit(#[from] crate::backend::OverDeviceLimit),
    /// No adapter name contains the requested text
    #[error("no GPU adapter named like {requested:?}; available: {available:?}")]
    AdapterNotFound {
        /// The [`HeadlessAdapter::Named`] text that matched nothing
        requested: String,
        /// Names of every adapter that was enumerated
        available: Vec<String>,
    },
    /// Failed to request a device
    #[error("failed to request device: {0}")]
    DeviceRequest(#[from] wgpu::RequestDeviceError),
    /// I/O error (e.g., saving PNG)
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Image encoding error
    #[error("image error: {0}")]
    ImageError(String),
    /// Compositor error
    #[error("compositor error: {0}")]
    Compositor(#[from] crate::compositor::CompositorError),
    /// GPU readback error
    #[error("GPU readback error: {0}")]
    GpuError(String),
    /// The frame drew less than its scene asked for. A test that means to
    /// drive a limit past its end allows the kind with
    /// [`HeadlessContext::allow_dropped`].
    #[error(
        "the frame dropped content: {0}. If the test drives this past its limit on \
         purpose, allow it with HeadlessContext::allow_dropped(kind, reason)"
    )]
    ContentDropped(crate::compositor::FidelityReport),
}

/// Picks the adapter for `pin` from everything the instance can enumerate.
///
/// Enumeration is what makes the choice deterministic: `request_adapter`
/// answers a power-preference query with whichever adapter the driver lists
/// first, and on a machine with two GPUs that has swapped between runs. With
/// nothing enumerated (some browsers), the windowed renderer's own
/// high-performance request is the fallback.
pub(crate) async fn select_adapter(
    instance: &wgpu::Instance,
    pin: &HeadlessAdapter,
) -> Result<wgpu::Adapter, HeadlessError> {
    let mut adapters = instance.enumerate_adapters(wgpu::Backends::all()).await;
    if adapters.is_empty() {
        return instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|_| HeadlessError::AdapterRequest);
    }

    if let HeadlessAdapter::Named(wanted) = pin {
        let needle = wanted.to_lowercase();
        let available: Vec<String> = adapters.iter().map(|a| a.get_info().name).collect();
        adapters.retain(|a| a.get_info().name.to_lowercase().contains(&needle));
        if adapters.is_empty() {
            return Err(HeadlessError::AdapterNotFound {
                requested: wanted.clone(),
                available,
            });
        }
    }

    let prefer_software = *pin == HeadlessAdapter::Software;
    adapters.sort_by_cached_key(|a| adapter_rank(&a.get_info(), prefer_software));
    adapters
        .into_iter()
        .next()
        .ok_or(HeadlessError::AdapterRequest)
}

/// Sort key for adapter selection: lower is better. The backend comes first so
/// an OpenGL view of a GPU never outranks its Vulkan/Metal/DX12 one, then the
/// device class, then the name as a stable tie-break between equal GPUs.
fn adapter_rank(info: &wgpu::AdapterInfo, prefer_software: bool) -> (u8, u8, String) {
    use wgpu::{Backend, DeviceType};
    let backend = match info.backend {
        Backend::Vulkan | Backend::Metal | Backend::Dx12 | Backend::BrowserWebGpu => 0,
        Backend::Gl => 1,
        _ => 2,
    };
    let device = match (info.device_type, prefer_software) {
        (DeviceType::Cpu, true) => 0,
        (DeviceType::DiscreteGpu, _) => 1,
        (DeviceType::IntegratedGpu, _) => 2,
        (DeviceType::VirtualGpu, _) => 3,
        (DeviceType::Cpu, false) => 4,
        (DeviceType::Other, _) => 5,
    };
    (backend, device, info.name.clone())
}

/// Headless rendering context for GPU rendering without a window.
///
/// Uses [`Compositor`] internally for all rendering, ensuring consistent
/// behavior between headless tests and windowed applications.
///
/// # Example
///
/// ```ignore
/// let config = HeadlessConfig::new(400, 300);
/// let mut ctx = pollster::block_on(HeadlessContext::new(config))?;
///
/// // Use compositor_mut() for Quad::to_instance()
/// let quad = Quad::new()
///     .at(100.0, 75.0)
///     .size(200.0, 150.0)
///     .color(Color::RED)
///     .shadow(8.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
///     .to_instance(ctx.compositor_mut());
///
/// ctx.render(&[quad], wgpu::Color::WHITE)?;
/// let pixels = ctx.read_pixels();
/// ```
pub struct HeadlessContext {
    adapter_info: wgpu::AdapterInfo,
    device: std::sync::Arc<wgpu::Device>,
    queue: std::sync::Arc<wgpu::Queue>,
    compositor: Compositor,
    textures: TextureManager,
    render_target: RenderTarget,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    /// Interaction state for ViewTree rendering
    interaction_state: InteractionContext,
    /// The display side of [`HeadlessConfig::hdr`]: where readback resolves
    /// the `Rgba16Float` scene to.
    #[cfg(feature = "hdr")]
    hdr: Option<HdrDisplay>,
    /// The display side of [`HeadlessConfig::display_p3`]: resolves the
    /// `Rgba16Float` linear extended-sRGB scene into Display P3 RGBA8 bytes.
    wide_gamut: Option<WideGamutDisplay>,
    /// Which drops a frame may have and still return its pixels.
    drop_policy: DropPolicy,
    /// What the last frame dropped or drew approximately.
    last_fidelity: FidelityReport,
    /// The display preferences the context renders under.
    preferences: crate::SystemPreferences,
    /// Per-axis overrides applied on top of `preferences`.
    preference_overrides: crate::PreferenceOverrides,
    /// Optional design tokens applied to trees laid out by this context.
    design_tokens: Option<crate::api::design::DesignTokens>,
}

/// A display target and the stage that resolves the HDR scene into it: an
/// sRGB texture for an SDR display, a raw UNORM texture holding the PQ signal
/// for HDR10.
#[cfg(feature = "hdr")]
struct HdrDisplay {
    target: RenderTarget,
    /// Readback borrows the context immutably (it is a query, not a render),
    /// while resolving lazily builds the bloom chain.
    resolve: std::cell::RefCell<crate::backend::HdrResolve>,
}

/// Display P3 SDR resolve target and pipeline for [`HeadlessConfig::display_p3`].
struct WideGamutDisplay {
    target: RenderTarget,
    resolve: crate::backend::pipelines::GamutResolvePipeline,
    encoding: crate::backend::pipelines::GamutOutputEncoding,
}

/// A [`HeadlessContext`]'s compositor and what it draws with, borrowed apart:
/// see [`HeadlessContext::compositor_parts`].
#[cfg(any(test, feature = "testing"))]
pub(crate) struct CompositorParts<'a> {
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
    pub(crate) render_target: &'a RenderTarget,
    pub(crate) compositor: &'a mut Compositor,
}

/// Creates a [`wgpu::Instance`] and selects a headless adapter, trying
/// [`wgpu::Backends::PRIMARY`] first (or `WGPU_BACKEND` if set) and falling
/// back to [`wgpu::Backends::SECONDARY`] when no primary adapter is available.
pub(crate) async fn select_instance_and_adapter(
    pin: &HeadlessAdapter,
) -> Result<(wgpu::Instance, wgpu::Adapter), HeadlessError> {
    let (instance, allow_fallback) = super::primary_instance();
    match select_adapter(&instance, pin).await {
        Ok(adapter) => Ok((instance, adapter)),
        Err(primary_err) if allow_fallback => {
            let fallback = super::secondary_instance(None);
            let adapter = select_adapter(&fallback, pin)
                .await
                .map_err(|_| primary_err)?;
            Ok((fallback, adapter))
        }
        Err(err) => Err(err),
    }
}

impl HeadlessContext {
    /// Creates a new headless rendering context.
    ///
    /// This is an async operation because wgpu device creation is async.
    /// Use `pollster::block_on` in tests.
    pub async fn new(config: HeadlessConfig) -> Result<Self, HeadlessError> {
        tracing::info!(
            width = config.width,
            height = config.height,
            "Creating headless context"
        );
        let (_instance, adapter) = select_instance_and_adapter(&config.adapter).await?;
        let adapter_info = adapter.get_info();
        tracing::info!(
            name = %adapter_info.name,
            backend = ?adapter_info.backend,
            device_type = ?adapter_info.device_type,
            driver = %adapter_info.driver,
            driver_info = %adapter_info.driver_info,
            pin = ?config.adapter,
            "Headless adapter"
        );

        let mut required_limits = super::device_limits(&adapter);
        if let Some(side) = config.max_texture_side {
            required_limits.max_texture_dimension_2d =
                required_limits.max_texture_dimension_2d.min(side);
        }
        if let Some(bytes) = config.max_buffer_size {
            let limits = &mut required_limits;
            limits.max_buffer_size = limits.max_buffer_size.min(bytes);
            limits.max_storage_buffer_binding_size =
                limits.max_storage_buffer_binding_size.min(bytes);
            limits.max_uniform_buffer_binding_size =
                limits.max_uniform_buffer_binding_size.min(bytes);
        }
        #[allow(unused_mut)]
        let mut required_features = wgpu::Features::empty();
        #[cfg(feature = "gpu-profiler")]
        {
            if config.gpu_timestamps && adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY)
            {
                required_features |= wgpu::Features::TIMESTAMP_QUERY;
            }
        }
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Headless Device"),
                required_features,
                required_limits,
                default_queue: wgpu::QueueDescriptor::default(),
                memory_hints: wgpu::MemoryHints::default(),
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        // Wrap in Arc for shared ownership (compositor needs them for text rendering).
        // wgpu::Device is !Send + !Sync on wasm32, where the engine shares this cross-platform Arc signature.
        #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
        let device = std::sync::Arc::new(device);
        let queue = std::sync::Arc::new(queue);

        // Create render target for readback
        let render_target = RenderTarget::new(
            &device,
            config.width,
            config.height,
            config.format,
            Some("Headless Render Target"),
        )?;

        // Create compositor - this handles all rendering
        let mut builder = CompositorBuilder::new().size(config.width, config.height);

        if config.with_text {
            builder = builder.with_text();
        }
        if config.bundled_fonts_only {
            builder = builder.bundled_fonts_only();
        }
        #[cfg(feature = "text")]
        {
            builder = builder
                .glyph_hinting(config.glyph_hinting)
                .glyph_dilation(config.glyph_dilation)
                .glyph_contrast(config.glyph_contrast);
        }
        if let Some((size, max_size)) = config.glyph_atlas {
            builder = builder
                .glyph_atlas_size(size)
                .glyph_atlas_max_size(max_size);
        }
        if let Some(max_pages) = config.glyph_atlas_max_pages {
            builder = builder.glyph_atlas_max_pages(max_pages);
        }
        if let Some((size, max_size)) = config.color_glyph_atlas {
            builder = builder
                .color_glyph_atlas_size(size)
                .color_glyph_atlas_max_size(max_size);
        }
        if let Some(max_pages) = config.color_glyph_atlas_max_pages {
            builder = builder.color_glyph_atlas_max_pages(max_pages);
        }
        if let Some(max_size) = config.sdf_atlas_max_size {
            builder = builder.sdf_atlas_max_size(max_size);
        }
        if let Some(max_pages) = config.sdf_atlas_max_pages {
            builder = builder.sdf_atlas_max_pages(max_pages);
        }

        builder = builder.prewarm(if config.with_vibrant_text {
            config.prewarm.with(Pipeline::VibrantText)
        } else {
            config.prewarm
        });
        if let Some(regions) = config.max_backdrop_regions {
            builder = builder.max_backdrop_regions(regions);
        }

        let mut compositor = builder.build(device.clone(), queue.clone(), config.format)?;
        compositor.set_scale_factor(config.scale_factor.max(0.001));
        compositor.set_preferences(config.preferences);
        let textures = TextureManager::new(&device);
        tracing::debug!(
            width = config.width,
            height = config.height,
            "Headless TextureManager created"
        );

        #[cfg(feature = "hdr")]
        let hdr = config
            .hdr
            .map(|encoding| -> Result<HdrDisplay, HeadlessError> {
                let display = crate::api::DisplayTarget::new(encoding);
                let display_format = match encoding {
                    crate::api::DisplayEncoding::Bt2100Pq => wgpu::TextureFormat::Rgba8Unorm,
                    _ => wgpu::TextureFormat::Rgba8UnormSrgb,
                };
                Ok(HdrDisplay {
                    target: RenderTarget::new(
                        &device,
                        config.width,
                        config.height,
                        display_format,
                        Some("Headless HDR Display Target"),
                    )?,
                    resolve: std::cell::RefCell::new(crate::backend::HdrResolve::new(
                        &device,
                        display_format,
                        display,
                        crate::api::HdrConfig::default(),
                    )),
                })
            })
            .transpose()?;

        let wide_gamut = if config.color_gamut == crate::api::ColorGamut::DisplayP3 {
            let display_format = wgpu::TextureFormat::Rgba8UnormSrgb;
            Some(WideGamutDisplay {
                target: RenderTarget::new(
                    &device,
                    config.width,
                    config.height,
                    display_format,
                    Some("Headless Display P3 Target"),
                )?,
                resolve: crate::backend::pipelines::GamutResolvePipeline::new(
                    &device,
                    display_format,
                ),
                encoding: crate::backend::pipelines::GamutOutputEncoding::DisplayP3Linear,
            })
        } else {
            None
        };

        Ok(Self {
            adapter_info,
            device,
            queue,
            compositor,
            textures,
            render_target,
            width: config.width,
            height: config.height,
            format: config.format,
            interaction_state: InteractionContext::new(),
            #[cfg(feature = "hdr")]
            hdr,
            wide_gamut,
            drop_policy: {
                let mut policy = DropPolicy::default();
                if config.report_dropped {
                    policy.tolerate_all();
                }
                policy
            },
            last_fidelity: FidelityReport::default(),
            preferences: config.preferences,
            preference_overrides: crate::PreferenceOverrides::default(),
            design_tokens: None,
        })
    }

    /// The effective display preferences this context renders under, with
    /// [`set_preference_overrides`](Self::set_preference_overrides) applied over
    /// the base [`system_preferences`](Self::system_preferences).
    pub fn preferences(&self) -> crate::SystemPreferences {
        self.preferences.with_overrides(self.preference_overrides)
    }

    /// The base display preferences set via [`HeadlessConfig::preferences`] or
    /// [`set_preferences`](Self::set_preferences), before any overrides.
    pub fn system_preferences(&self) -> crate::SystemPreferences {
        self.preferences
    }

    /// Renders under `preferences` as the base system preferences from the next
    /// frame: a kiosk driving its display through this context passes what it
    /// reads with [`SystemPreferences::detect`](crate::SystemPreferences::detect).
    pub fn set_preferences(&mut self, preferences: crate::SystemPreferences) {
        self.preferences = preferences;
        self.compositor.set_preferences(self.preferences());
    }

    /// Sets per-axis overrides on top of [`system_preferences`](Self::system_preferences),
    /// matching [`Renderer::set_preference_overrides`](crate::Renderer::set_preference_overrides).
    pub fn set_preference_overrides(&mut self, overrides: crate::PreferenceOverrides) {
        self.preference_overrides = overrides;
        self.compositor.set_preferences(self.preferences());
    }

    /// The overrides set by [`set_preference_overrides`](Self::set_preference_overrides).
    pub fn preference_overrides(&self) -> crate::PreferenceOverrides {
        self.preference_overrides
    }

    /// Sets the display scale factor on the compositor and text renderer.
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.compositor.set_scale_factor(scale);
    }

    /// Returns the current display scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.compositor.scale_factor()
    }

    /// Returns the render target's logical dimensions (`physical / scale_factor`).
    pub fn logical_size(&self) -> (f32, f32) {
        let scale = self.scale_factor();
        (self.width as f32 / scale, self.height as f32 / scale)
    }

    /// Resizes the headless render target and compositor to `width × height`
    /// physical pixels.
    ///
    /// # Errors
    ///
    /// Returns [`HeadlessError::OverDeviceLimit`] if either dimension exceeds
    /// the device's maximum 2D texture size, leaving the context unchanged.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), HeadlessError> {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width && height == self.height {
            return Ok(());
        }
        let render_target = RenderTarget::new(
            &self.device,
            width,
            height,
            self.format,
            Some("Headless Render Target"),
        )?;
        #[cfg(feature = "hdr")]
        let hdr_target = match &self.hdr {
            Some(hdr) => Some(RenderTarget::new(
                &self.device,
                width,
                height,
                hdr.target.format,
                Some("Headless HDR Display Target"),
            )?),
            None => None,
        };
        let wide_gamut_target = match &self.wide_gamut {
            Some(wg) => Some(RenderTarget::new(
                &self.device,
                width,
                height,
                wg.target.format,
                Some("Headless Display P3 Target"),
            )?),
            None => None,
        };
        self.compositor.resize(&self.device, width, height)?;
        self.render_target = render_target;
        #[cfg(feature = "hdr")]
        if let (Some(hdr), Some(target)) = (&mut self.hdr, hdr_target) {
            hdr.target = target;
        }
        if let (Some(wg), Some(target)) = (&mut self.wide_gamut, wide_gamut_target) {
            wg.target = target;
        }
        self.width = width;
        self.height = height;
        Ok(())
    }

    /// Returns the blend space implied by this context's render target format.
    pub fn blend_space(&self) -> crate::backend::BlendSpace {
        crate::backend::BlendSpace::of_format(self.format)
    }

    /// Sets the design tokens applied to trees laid out by
    /// [`layout_view_tree`](Self::layout_view_tree).
    pub fn set_design_tokens(&mut self, tokens: crate::api::design::DesignTokens) {
        self.design_tokens = Some(tokens);
    }

    /// Returns the design tokens set via [`set_design_tokens`](Self::set_design_tokens),
    /// if any.
    pub fn design_tokens(&self) -> Option<&crate::api::design::DesignTokens> {
        self.design_tokens.as_ref()
    }

    /// Sets the OpenType features every run in `family` is shaped with unless
    /// the run overrides the same tag, matching
    /// [`Renderer::set_family_default_features`](crate::Renderer::set_family_default_features).
    #[cfg(feature = "text")]
    pub fn set_family_default_features(
        &mut self,
        family: impl Into<String>,
        features: crate::api::FontFeatures,
    ) -> Result<(), crate::CompositorError> {
        self.compositor
            .set_family_default_features(family, features)
    }

    /// Lets frames that drop `kind` return their pixels; `reason` says why
    /// the test expects it, as `#[allow(lint, reason = "…")]` does.
    ///
    /// A frame that drops any other kind is still
    /// [`HeadlessError::ContentDropped`]. Read the counts from
    /// [`last_fidelity_report`](Self::last_fidelity_report).
    pub fn allow_dropped(&mut self, kind: Dropped, reason: &'static str) -> &mut Self {
        self.drop_policy.allow(kind, reason);
        self
    }

    /// What the last frame dropped or drew approximately, whether or not it
    /// returned its pixels.
    pub fn last_fidelity_report(&self) -> FidelityReport {
        self.last_fidelity
    }

    /// Takes the frame's report, keeps it, and holds it to the drop policy.
    fn settle_fidelity(&mut self) -> Result<(), HeadlessError> {
        let images = self.textures.take_failed_images();
        self.compositor.note_dropped(Dropped::Image, images);
        let shrunk = self.textures.take_shrunk_images();
        self.compositor.note_degraded(Degraded::Image, shrunk);
        let report = self.compositor.take_fidelity_report();
        let checked = self.drop_policy.check(&report);
        if checked.is_ok() {
            crate::compositor::warn_on_start(&report, &self.last_fidelity);
        }
        self.last_fidelity = report;
        checked.map_err(HeadlessError::ContentDropped)
    }

    /// The HDR resolve stage of an [`hdr`](HeadlessConfig::hdr) context, for
    /// setting its tone mapping and bloom; `None` for an SDR context.
    #[cfg(feature = "hdr")]
    #[doc(hidden)]
    pub fn hdr_resolve_mut(&mut self) -> Option<&mut crate::backend::HdrResolve> {
        self.hdr.as_mut().map(|hdr| hdr.resolve.get_mut())
    }

    /// The GPU this context renders on, as pinned by
    /// [`HeadlessConfig::adapter`].
    #[inline]
    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.adapter_info
    }

    /// Returns a mutable reference to the compositor.
    ///
    /// Use this for `Quad::to_instance()` which needs compositor access
    /// for material registration.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let quad = Quad::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .shadow(8.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
    ///     .to_instance(ctx.compositor_mut());
    /// ```
    #[inline]
    pub fn compositor_mut(&mut self) -> &mut Compositor {
        &mut self.compositor
    }

    /// Returns a reference to the compositor.
    #[inline]
    pub fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    /// The compositor with the device, queue and render target it draws
    /// with, borrowed apart, for code that records its own frames into the
    /// context.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn compositor_parts(&mut self) -> CompositorParts<'_> {
        CompositorParts {
            device: &self.device,
            queue: &self.queue,
            render_target: &self.render_target,
            compositor: &mut self.compositor,
        }
    }

    /// Renders quad instances to the internal render target.
    ///
    /// Materials are handled automatically - just use `Quad::to_instance(ctx.compositor_mut())`
    /// when creating instances.
    ///
    /// # Errors
    ///
    /// [`HeadlessError`] if the frame could not be drawn, or dropped content
    /// its policy does not allow ([`allow_dropped`](Self::allow_dropped)).
    pub fn render(
        &mut self,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<(), HeadlessError> {
        self.render_at_time(instances, clear_color, 0.0)
    }

    /// Renders quad instances with a specific time value for animations.
    ///
    /// # Errors
    ///
    /// As [`render`](Self::render).
    pub fn render_at_time(
        &mut self,
        instances: &[QuadInstance],
        clear_color: wgpu::Color,
        time: f64,
    ) -> Result<(), HeadlessError> {
        use crate::Color;

        #[cfg(feature = "profiler")]
        {
            let frame_number = self.compositor.frame_number;
            self.compositor.profiler.begin_frame(frame_number);
        }

        let clear = Some(Color::linear(
            clear_color.r as f32,
            clear_color.g as f32,
            clear_color.b as f32,
            clear_color.a as f32,
        ));

        // Use compositor's render_to_view which handles everything
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Render Encoder"),
            });

        #[cfg(feature = "profiler")]
        let render_start = web_time::Instant::now();

        let rendered = self.compositor.render_to_view(
            &mut encoder,
            &self.render_target.view,
            instances,
            clear,
            time,
            Some(&self.textures),
            None,
        );

        #[cfg(feature = "profiler")]
        self.compositor
            .profiler
            .record_phase("render", render_start.elapsed());
        #[cfg(feature = "profiler")]
        let submit_start = web_time::Instant::now();

        self.queue.submit(std::iter::once(encoder.finish()));

        #[cfg(feature = "profiler")]
        {
            self.compositor
                .profiler
                .record_phase("submit", submit_start.elapsed());
            let stats = self.compositor.render_stats();
            let dmg = self.compositor.damage_stats();
            let snapshot = crate::compositor::FrameSnapshot {
                #[cfg(feature = "gpu-profiler")]
                gpu_timing: self.compositor.gpu_frame_timing(),
                quad_count: stats.quad_count.max(instances.len() as u32),
                text_region_count: stats.text_region_count,
                draw_call_count: stats.draw_call_count.max(1),
                render_target_count: stats.render_target_count.max(1),
                delta_upload: self.compositor.delta_upload_stats(),
                #[cfg(feature = "text")]
                text_cache: Some(self.compositor.text_cache_stats()),
                damage_region_count: dmg.region_count,
                damage_area_fraction: dmg.area_fraction,
            };
            self.compositor.profiler.end_frame(snapshot);
        }

        let settled = self.settle_fidelity();
        rendered?;
        settled
    }

    /// Reads back pixels from the render target as RGBA bytes.
    ///
    /// Returns a Vec with `width * height * 4` bytes (RGBA).
    pub fn read_pixels(&self) -> Result<Vec<u8>, HeadlessError> {
        let readback = TextureReadback::new(&self.device, self.width, self.height)?;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Readback Encoder"),
            });

        #[cfg(feature = "hdr")]
        let presented = if let Some(hdr) = &self.hdr {
            hdr.resolve.borrow_mut().encode(
                &mut encoder,
                &self.device,
                &self.render_target,
                &hdr.target.view,
            )?;
            &hdr.target.texture
        } else if let Some(wg) = &self.wide_gamut {
            wg.resolve.encode(
                &mut encoder,
                &self.device,
                &crate::backend::pipelines::GamutResolveParams {
                    source: &self.render_target.view,
                    target: &wg.target.view,
                    encoding: wg.encoding,
                    alpha_mode: wgpu::CompositeAlphaMode::Opaque,
                },
            );
            &wg.target.texture
        } else {
            &self.render_target.texture
        };
        #[cfg(not(feature = "hdr"))]
        let presented = if let Some(wg) = &self.wide_gamut {
            wg.resolve.encode(
                &mut encoder,
                &self.device,
                &crate::backend::pipelines::GamutResolveParams {
                    source: &self.render_target.view,
                    target: &wg.target.view,
                    encoding: wg.encoding,
                    alpha_mode: wgpu::CompositeAlphaMode::Opaque,
                },
            );
            &wg.target.texture
        } else {
            &self.render_target.texture
        };

        readback.copy_texture_to_buffer(&mut encoder, presented);
        self.queue.submit(std::iter::once(encoder.finish()));

        readback
            .read_pixels_blocking(&self.device)
            .map_err(|e| HeadlessError::GpuError(e.to_string()))
    }

    /// Reads back the current render target and encodes it as PNG bytes.
    #[cfg(feature = "png")]
    pub fn to_png(&self) -> Result<Vec<u8>, HeadlessError> {
        let rgba = self.read_pixels()?;
        crate::backend::Screenshot {
            width: self.width,
            height: self.height,
            rgba,
        }
        .to_png()
        .map_err(|e| HeadlessError::ImageError(e.to_string()))
    }

    /// Saves the current render target to a PNG file.
    ///
    /// Writes through a sibling `.partial` file and renames into place so
    /// external readers polling `path` never observe a half-written image.
    #[cfg(feature = "png")]
    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<(), HeadlessError> {
        let path = path.as_ref();
        let Some(file_name) = path.file_name() else {
            return Err(HeadlessError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("PNG output path has no file name: {}", path.display()),
            )));
        };
        let png = self.to_png()?;
        let mut partial_name = file_name.to_os_string();
        partial_name.push(".partial");
        let partial = path.with_file_name(partial_name);
        std::fs::write(&partial, png)?;
        if let Err(err) = std::fs::rename(&partial, path) {
            let _ = std::fs::remove_file(&partial);
            return Err(HeadlessError::Io(err));
        }
        Ok(())
    }

    /// Renders an animation sequence and saves each frame as a PNG.
    ///
    /// Calls `frame_fn` for each frame with `(frame_index, elapsed_seconds)`,
    /// renders the returned instances, and saves to `{output_dir}/{name}_{frame:03}.png`.
    ///
    /// # Arguments
    /// * `output_dir` - Directory to save frames in (created if it doesn't exist)
    /// * `name` - Base name for frame files
    /// * `frame_count` - Number of frames to render
    /// * `fps` - Frames per second (determines time step between frames)
    /// * `clear_color` - Background clear color
    /// * `frame_fn` - Returns quad instances for each frame: `(frame_index, elapsed_seconds)`
    ///
    /// # Example
    ///
    /// ```ignore
    /// ctx.save_animation(
    ///     "/tmp/spring_anim",
    ///     "spring",
    ///     60,
    ///     30.0,
    ///     wgpu::Color::WHITE,
    ///     |frame, time| {
    ///         let x = 100.0 + spring_position(time) * 200.0;
    ///         vec![Quad::new().at(x, 100.0).size(50.0, 50.0).color(Color::RED)
    ///             .to_raw_instance()]
    ///     },
    /// )?;
    /// ```
    #[cfg(feature = "png")]
    pub fn save_animation<F>(
        &mut self,
        output_dir: impl AsRef<Path>,
        name: &str,
        frame_count: usize,
        fps: f32,
        clear_color: wgpu::Color,
        mut frame_fn: F,
    ) -> Result<Vec<PathBuf>, HeadlessError>
    where
        F: FnMut(usize, f32) -> Vec<QuadInstance>,
    {
        let dir = output_dir.as_ref();
        std::fs::create_dir_all(dir)?;

        let dt = 1.0 / fps;
        let mut paths = Vec::with_capacity(frame_count);

        for frame in 0..frame_count {
            let time = frame as f32 * dt;
            let instances = frame_fn(frame, time);

            self.render_at_time(&instances, clear_color, f64::from(time))?;

            let path = dir.join(format!("{name}_{frame:03}.png"));
            image::save_buffer(
                &path,
                &self.read_pixels()?,
                self.width,
                self.height,
                image::ColorType::Rgba8,
            )
            .map_err(|e| HeadlessError::ImageError(e.to_string()))?;

            paths.push(path);
        }

        Ok(paths)
    }

    /// Renders a ViewTree animation sequence, advancing interaction state each frame.
    ///
    /// Each frame advances the internal `InteractionContext` by `1/fps` seconds,
    /// which ticks spring animations, hover transitions, etc. Each frame renders
    /// as [`HeadlessFrame::animated_view_tree`] does.
    ///
    /// # Arguments
    /// * `output_dir` - Directory to save frames in (created if it doesn't exist)
    /// * `name` - Base name for frame files
    /// * `tree` - The ViewTree to render (should have animations in progress)
    /// * `frame_count` - Number of frames to render
    /// * `fps` - Frames per second (determines animation time step)
    /// * `clear_color` - Background clear color
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Set up a hover state to trigger spring animation
    /// ctx.interaction_state_mut().set_hovered(some_node_id);
    ///
    /// // Dump 60 frames at 30fps (2 seconds of animation)
    /// let frames = ctx.save_view_tree_animation(
    ///     "/tmp/hover_anim",
    ///     "hover",
    ///     &tree,
    ///     60,
    ///     30.0,
    ///     wgpu::Color::WHITE,
    /// )?;
    /// ```
    #[cfg(feature = "png")]
    pub fn save_view_tree_animation(
        &mut self,
        output_dir: impl AsRef<Path>,
        name: &str,
        tree: &ViewTree,
        frame_count: usize,
        fps: f32,
        clear_color: wgpu::Color,
    ) -> Result<Vec<PathBuf>, HeadlessError> {
        let dir = output_dir.as_ref();
        std::fs::create_dir_all(dir)?;

        let dt = 1.0 / fps;
        let mut paths = Vec::with_capacity(frame_count);

        for frame in 0..frame_count {
            // Advance animation state
            self.interaction_state.update_animations(dt);

            let pixels = self.frame(clear_color).animated_view_tree(tree).render()?;

            let path = dir.join(format!("{name}_{frame:03}.png"));
            image::save_buffer(
                &path,
                &pixels,
                self.width,
                self.height,
                image::ColorType::Rgba8,
            )
            .map_err(|e| HeadlessError::ImageError(e.to_string()))?;

            paths.push(path);
        }

        Ok(paths)
    }

    /// Returns a mutable reference to the interaction state.
    ///
    /// Use this to set hover/press/focus states before calling
    /// [`save_view_tree_animation`](Self::save_view_tree_animation).
    pub fn interaction_state_mut(&mut self) -> &mut InteractionContext {
        &mut self.interaction_state
    }

    /// Returns a reference to the interaction state.
    pub fn interaction_state(&self) -> &InteractionContext {
        &self.interaction_state
    }

    /// Resets the interaction state (hover, press, focus, active transitions)
    /// to a fresh context so one headless device can serve multiple independent
    /// scenes without leaking state between them.
    pub fn reset_interaction_state(&mut self) {
        self.interaction_state = InteractionContext::new();
    }

    /// Returns a reference to the device.
    #[inline]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Returns the device as an Arc for sharing.
    #[inline]
    pub fn device_arc(&self) -> std::sync::Arc<wgpu::Device> {
        self.device.clone()
    }

    /// Returns a reference to the queue.
    #[inline]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Returns the queue as an Arc for sharing.
    #[inline]
    pub fn queue_arc(&self) -> std::sync::Arc<wgpu::Queue> {
        self.queue.clone()
    }

    /// Returns the render target dimensions.
    #[inline]
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns a reference to the render target.
    #[inline]
    #[doc(hidden)]
    pub fn render_target(&self) -> &RenderTarget {
        &self.render_target
    }

    /// Returns the texture format.
    #[inline]
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Returns the texture bind group layout for creating texture bind groups.
    ///
    /// Use this when loading textures via [`TextureManager`].
    #[inline]
    pub fn texture_bind_group_layout(&self) -> Option<&wgpu::BindGroupLayout> {
        self.compositor.texture_bind_group_layout()
    }

    /// Returns a reference to the texture manager.
    ///
    /// Use this for passing textures to rendering methods or inspecting
    /// loaded textures.
    pub fn textures(&self) -> &TextureManager {
        &self.textures
    }

    /// Loads an RGBA8 texture into this context's [`TextureManager`] so views
    /// and quads referencing the returned [`TextureId`](crate::api::TextureId)
    /// resolve automatically during [`frame`](Self::frame) rendering.
    pub fn load_rgba_texture(
        &mut self,
        width: u32,
        height: u32,
        pixels: &[u8],
        label: Option<&str>,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>> {
        let layout = self.compositor.texture_bind_group_layout()?;
        Some(self.textures.load_rgba(
            &self.device,
            &self.queue,
            layout,
            width,
            height,
            pixels,
            label,
        ))
    }

    /// Registers a view of a texture another renderer draws into, to show
    /// with [`View::foreign_texture`](crate::View::foreign_texture) or
    /// [`Quad::foreign_texture`](crate::Quad::foreign_texture) — the headless
    /// twin of [`Renderer::register_foreign_texture`](crate::Renderer::register_foreign_texture).
    ///
    /// # Errors
    ///
    /// The [`ForeignTextureError`](crate::ForeignTextureError) naming the
    /// requirement the texture misses.
    pub fn register_foreign_texture(
        &mut self,
        view: std::sync::Arc<wgpu::TextureView>,
    ) -> Result<crate::api::ForeignTextureId, crate::api::ForeignTextureError> {
        let layout = self
            .compositor
            .texture_bind_group_layout()
            .ok_or(crate::api::ForeignTextureError::CompositorNotInitialized)?;
        self.textures.register_foreign(&self.device, layout, view)
    }

    /// Replaces a foreign texture's view; see
    /// [`Renderer::update_foreign_texture`](crate::Renderer::update_foreign_texture).
    ///
    /// # Errors
    ///
    /// [`ForeignTextureError::NotFound`](crate::ForeignTextureError::NotFound)
    /// for an unregistered id, or the error naming the requirement the new
    /// texture misses.
    pub fn update_foreign_texture(
        &mut self,
        id: crate::api::ForeignTextureId,
        view: std::sync::Arc<wgpu::TextureView>,
    ) -> Result<(), crate::api::ForeignTextureError> {
        let layout = self
            .compositor
            .texture_bind_group_layout()
            .ok_or(crate::api::ForeignTextureError::CompositorNotInitialized)?;
        self.textures.update_foreign(&self.device, layout, id, view)
    }

    /// Loads an SVG image as a GPU texture.
    ///
    /// Rasterizes the SVG at the given `width` × `height` (logical pixels),
    /// scaled by `scale_factor` for HiDPI. Returns a [`TextureId`](crate::TextureId) for use
    /// in materials and template rendering.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let icon_id = ctx.load_svg_texture(svg_bytes, 16, 16, 2.0, Some("icon"))?
    ///     .expect("SVG rasterization failed");
    /// ```
    #[cfg(feature = "svg")]
    pub fn load_svg_texture(
        &mut self,
        svg_data: &[u8],
        width: u32,
        height: u32,
        scale_factor: f32,
        label: Option<&str>,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>> {
        tracing::debug!(
            width,
            height,
            scale_factor,
            label,
            "HeadlessContext loading SVG texture"
        );
        let layout = self.compositor.texture_bind_group_layout()?;
        Some(self.textures.load_svg(
            &self.device,
            &self.queue,
            layout,
            svg_data,
            width,
            height,
            scale_factor,
            label,
        ))
    }

    /// Resolves every image source in the tree to a texture and writes it
    /// into the view's style: [`View::raster_image`](crate::View::raster_image)
    /// bytes are decoded once at native size, and
    /// `View::svg_image` sources (requires the `svg` feature) are rasterized at
    /// their laid-out physical size (`laid-out size × scale`).
    ///
    /// Call after the tree is laid out, before rendering it. The headless
    /// counterpart of `Renderer::resolve_images`, so golden tests render the
    /// same images as the live app. Views whose bytes fail to decode are
    /// skipped with a warning and render no image.
    pub fn resolve_images(&mut self, tree: &mut crate::layout::ViewTree, scale: f32) {
        super::image_resolve::resolve_images(
            &mut self.textures,
            &self.device,
            &self.queue,
            self.compositor.texture_bind_group_layout(),
            tree,
            scale,
            false,
        );
    }

    /// Loads an animated image (GIF, APNG, or animated WebP) from encoded bytes
    /// into this headless context's texture manager.
    #[cfg(feature = "raster-images")]
    pub fn load_animated_image(
        &mut self,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>> {
        let layout = self.compositor.texture_bind_group_layout()?;
        Some(
            self.textures
                .load_animated_image(&self.device, &self.queue, layout, bytes, label),
        )
    }

    /// Creates an animated texture from pre-decoded or procedural RGBA8 frames.
    pub fn create_animated_rgba(
        &mut self,
        data: crate::backend::textures::AnimatedImageData,
        label: Option<&str>,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>> {
        let layout = self.compositor.texture_bind_group_layout()?;
        Some(
            self.textures
                .create_animated_rgba(&self.device, &self.queue, layout, data, label),
        )
    }

    /// Deterministically advances all active animated textures by `dt`,
    /// uploading only textures whose displayed frame changed.
    pub fn advance_animated_textures(&mut self, dt: std::time::Duration) -> bool {
        self.textures.advance_animated_textures(&self.queue, dt)
    }

    /// Returns the shortest remaining duration until any active animated
    /// texture needs to advance, or `None` when idle.
    pub fn next_animated_texture_wake(&self) -> Option<std::time::Duration> {
        self.textures.next_animated_texture_wake()
    }

    /// Returns a read-only playback snapshot for an animated texture.
    pub fn animated_texture_info(
        &self,
        id: crate::api::TextureId,
    ) -> Option<crate::backend::textures::AnimatedTextureInfo> {
        self.textures.animated_texture_info(id)
    }

    /// Lays out one frame of `tree` with this context's text renderer and
    /// interaction state: the headless counterpart of
    /// `Renderer::layout_view_tree`, so a test steps a tree through the same
    /// frame the live app does, size transitions and presence included. `dt`
    /// is the seconds the frame advances.
    ///
    /// # Errors
    ///
    /// [`LayoutError::TextMeasurerNotAvailable`](crate::layout::LayoutError::TextMeasurerNotAvailable)
    /// if the context was built without text, or any error a layout pass
    /// returns.
    #[cfg(feature = "text")]
    pub fn layout_view_tree(
        &mut self,
        tree: &mut ViewTree,
        width: f32,
        height: f32,
        dt: f32,
    ) -> Result<(), crate::layout::LayoutError> {
        tree.set_scale_factor(self.scale_factor());
        if let Some(tokens) = self.design_tokens {
            tree.set_design_tokens(tokens);
        }
        tree.set_motion_preference(self.preferences().motion);
        let text_renderer = self
            .compositor
            .text_renderer_mut()
            .ok_or(crate::layout::LayoutError::TextMeasurerNotAvailable)?;
        self.interaction_state
            .layout_frame(tree, width, height, dt, text_renderer)
    }

    /// Clears the render target to a solid color.
    pub fn clear(&mut self, color: wgpu::Color) {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Clear Encoder"),
            });

        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Headless Clear Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.render_target.view,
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

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Starts a frame drawn into this context's target: the headless twin of
    /// [`Renderer::frame`](crate::Renderer::frame), whose verbs it shares and
    /// whose drawing code it runs. See [`HeadlessFrame`] for where the two
    /// differ.
    pub fn frame(&mut self, clear_color: wgpu::Color) -> HeadlessFrame<'_> {
        HeadlessFrame {
            ctx: self,
            scene: FrameScene::default(),
            clear_color,
            time: 0.0,
            interpolation_alpha: 1.0,
            cursor: None,
        }
    }

    /// Renders one laid-out tree on the unified clipped path as
    /// [`HeadlessFrame::view_tree`] does, and returns the pixels as RGBA
    /// bytes.
    ///
    /// # Errors
    ///
    /// [`HeadlessError`] if the frame could not be drawn or read back.
    pub fn render_view_tree(
        &mut self,
        tree: &ViewTree,
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, HeadlessError> {
        self.frame(clear_color).view_tree(tree).render()
    }

    /// Renders pre-built [`ClippedQuadGroup`](crate::layout::ClippedQuadGroup)s
    /// as [`HeadlessFrame::clipped_groups`] does, and returns the pixels as
    /// RGBA bytes. Text must be queued via
    /// `compositor_mut().queue_positioned_text()` first.
    ///
    /// # Errors
    ///
    /// [`HeadlessError`] if the frame could not be drawn or read back, or
    /// dropped content its policy does not allow.
    pub fn render_clipped_groups(
        &mut self,
        groups: &[crate::layout::ClippedQuadGroup],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, HeadlessError> {
        self.frame(clear_color)
            .clipped_groups(groups.to_vec())
            .render()
    }
}

/// A frame being built for a [`HeadlessContext`]: [`Frame`](crate::Frame)'s
/// verbs, assembled and drawn by the code a window's frame runs.
///
/// It differs from a window's frame in three ways: it does not lay trees out
/// (lay them out first, with [`HeadlessContext::layout_view_tree`]), its shader
/// time defaults to zero unless set with [`time`](Self::time), and it walks a
/// clipped tree in full rather than through the tree's caches, which need the
/// tree mutably — so scroll content draws inline, not from a content layer.
#[must_use = "a frame draws nothing until it is rendered"]
pub struct HeadlessFrame<'c> {
    ctx: &'c mut HeadlessContext,
    scene: FrameScene<'c>,
    clear_color: wgpu::Color,
    time: f64,
    interpolation_alpha: f32,
    cursor: Option<&'c crate::backend::CursorPosition>,
}

impl<'c> HeadlessFrame<'c> {
    /// Sets the shader animation time passed to time-driven effects, in seconds.
    pub fn time(mut self, time: f64) -> Self {
        self.time = time;
        self
    }

    /// Sets the fixed-timestep interpolation factor (`0.0..=1.0`, default
    /// `1.0`) used by subsequent [`view_tree`](Self::view_tree) and
    /// [`animated_view_tree`](Self::animated_view_tree) calls to interpolate
    /// scroll offsets between ticks.
    pub fn interpolation_alpha(mut self, alpha: f32) -> Self {
        self.interpolation_alpha = alpha;
        self
    }

    /// Adds a laid-out tree on the unified clipped path, as
    /// [`Frame::view_tree`](crate::Frame::view_tree) does: `Overflow::Hidden` /
    /// `Overflow::Scroll` clipping (rect and rounded), `clip_shape`,
    /// `alpha_mask`, `filter` effects, transformed-tree RTT compositing, screen
    /// transitions, shared-element morphs, and overlays. Trees accumulate in
    /// `(z, call_order)` order, later calls drawing above earlier ones at equal
    /// z (quads and text alike).
    pub fn view_tree(mut self, tree: &ViewTree) -> Self {
        self.scene.add_tree(
            &mut self.ctx.compositor,
            &mut self.ctx.interaction_state,
            ClippedTree::Uncached {
                tree,
                alpha: self.interpolation_alpha,
            },
            false,
        );
        self
    }

    /// Adds a laid-out tree on the unified clipped path as
    /// [`view_tree`](Self::view_tree) does, with the hover, press, and focus
    /// styles of the context's interaction state — as
    /// [`Frame::animated_view_tree`](crate::Frame::animated_view_tree) does.
    pub fn animated_view_tree(mut self, tree: &ViewTree) -> Self {
        self.scene.add_tree(
            &mut self.ctx.compositor,
            &mut self.ctx.interaction_state,
            ClippedTree::Uncached {
                tree,
                alpha: self.interpolation_alpha,
            },
            true,
        );
        self
    }

    /// Adds quads, as [`Frame::quads`](crate::Frame::quads) does.
    pub fn quads(mut self, quads: &'c [Quad]) -> Self {
        self.scene.quads(quads);
        self
    }

    /// Adds prepared text drawn over the scene, as
    /// [`Frame::text_instances`](crate::Frame::text_instances) does.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn text_instances(mut self, instances: &'c [crate::TextInstance]) -> Self {
        self.scene.text_instances(instances);
        self
    }

    /// Adds quads and text that come from no tree, as
    /// [`Frame::add_render_data`](crate::Frame::add_render_data) does.
    pub fn add_render_data(mut self, quads: Vec<Quad>, text: Vec<PositionedText>) -> Self {
        self.scene
            .add_render_data(&mut self.ctx.compositor, quads, text);
        self
    }

    /// Makes `groups` the frame's clipped content, as
    /// [`Frame::clipped_groups`](crate::Frame::clipped_groups) does.
    pub fn clipped_groups(mut self, groups: Vec<crate::layout::ClippedQuadGroup>) -> Self {
        self.scene.clipped_groups(groups);
        self
    }

    /// Sets the cursor position for cursor-relative material lighting.
    pub fn cursor(mut self, cursor: &'c crate::backend::CursorPosition) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// Submits the frame to the GPU and validates its fidelity without reading
    /// pixels back to the CPU.
    ///
    /// Use this when stepping intermediate frames of a multi-frame render,
    /// then call [`HeadlessContext::read_pixels`], [`HeadlessContext::to_png`],
    /// or [`HeadlessContext::save_png`] once on the final frame.
    ///
    /// # Errors
    ///
    /// [`HeadlessError`] if the frame could not be drawn or dropped content
    /// the context's policy does not allow
    /// ([`HeadlessContext::allow_dropped`]).
    pub fn submit(self) -> Result<(), HeadlessError> {
        self.draw_and_settle().map(|_| ())
    }

    /// Draws the frame into the context's target and reads it back as RGBA
    /// bytes.
    ///
    /// # Errors
    ///
    /// [`HeadlessError`] if the frame could not be drawn or read back, or
    /// dropped content the context's policy does not allow
    /// ([`HeadlessContext::allow_dropped`]).
    pub fn render(self) -> Result<Vec<u8>, HeadlessError> {
        let ctx = self.draw_and_settle()?;
        ctx.read_pixels()
    }

    fn draw_and_settle(self) -> Result<&'c HeadlessContext, HeadlessError> {
        let Self {
            ctx,
            scene,
            clear_color,
            time,
            cursor,
            interpolation_alpha: _,
        } = self;
        if let Some(ref mut timestamps) = ctx.compositor.gpu_timestamps {
            timestamps.begin_frame(&ctx.device, &ctx.queue);
        }
        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Headless Frame Encoder"),
            });
        let drawn = scene.draw(SceneTarget {
            device: &ctx.device,
            queue: &ctx.queue,
            compositor: &mut ctx.compositor,
            textures: &mut ctx.textures,
            encoder: &mut encoder,
            output: &ctx.render_target.view,
            clear_color,
            time,
            texture: None,
            texture_id: None,
            cursor,
        });
        if drawn.is_ok() {
            ctx.queue.submit(std::iter::once(encoder.finish()));
            if let Some(ref mut timestamps) = ctx.compositor.gpu_timestamps {
                timestamps.after_submit();
            }
        }
        release_frame_targets(&mut ctx.compositor, &mut ctx.textures);
        let settled = ctx.settle_fidelity();
        drawn?;
        settled?;
        Ok(ctx)
    }
}

#[cfg(test)]
mod adapter_pin_tests {
    use super::*;
    use wgpu::{Backend, DeviceType};

    fn info(name: &str, backend: Backend, device_type: DeviceType) -> wgpu::AdapterInfo {
        wgpu::AdapterInfo {
            name: name.to_owned(),
            vendor: 0,
            device: 0,
            device_type,
            device_pci_bus_id: String::new(),
            driver: String::new(),
            driver_info: String::new(),
            backend,
            subgroup_min_size: 0,
            subgroup_max_size: 0,
            transient_saves_memory: Some(false),
            limit_bucket: None,
        }
    }

    fn best(infos: &[wgpu::AdapterInfo], prefer_software: bool) -> &str {
        infos
            .iter()
            .min_by_key(|i| adapter_rank(i, prefer_software))
            .map(|i| i.name.as_str())
            .expect("non-empty")
    }

    #[test]
    fn primary_prefers_discrete_over_integrated_and_gl() {
        let infos = [
            info(
                "NVIDIA GeForce RTX 5090/PCIe/SSE2",
                Backend::Gl,
                DeviceType::Other,
            ),
            info(
                "AMD Ryzen 9 (RADV)",
                Backend::Vulkan,
                DeviceType::IntegratedGpu,
            ),
            info(
                "NVIDIA GeForce RTX 5090",
                Backend::Vulkan,
                DeviceType::DiscreteGpu,
            ),
            info("llvmpipe", Backend::Vulkan, DeviceType::Cpu),
        ];
        assert_eq!(best(&infos, false), "NVIDIA GeForce RTX 5090");
    }

    #[test]
    fn gl_only_wins_when_it_is_all_there_is() {
        let infos = [info("Mesa Intel", Backend::Gl, DeviceType::Other)];
        assert_eq!(best(&infos, false), "Mesa Intel");
    }

    #[test]
    fn software_prefers_cpu_then_falls_back_to_primary_order() {
        let with_cpu = [
            info(
                "NVIDIA GeForce RTX 5090",
                Backend::Vulkan,
                DeviceType::DiscreteGpu,
            ),
            info("llvmpipe", Backend::Vulkan, DeviceType::Cpu),
        ];
        assert_eq!(best(&with_cpu, true), "llvmpipe");

        let without_cpu = [
            info(
                "AMD Ryzen 9 (RADV)",
                Backend::Vulkan,
                DeviceType::IntegratedGpu,
            ),
            info(
                "NVIDIA GeForce RTX 5090",
                Backend::Vulkan,
                DeviceType::DiscreteGpu,
            ),
        ];
        assert_eq!(best(&without_cpu, true), "NVIDIA GeForce RTX 5090");
    }

    #[test]
    fn equal_gpus_tie_break_on_name_so_the_pick_is_stable() {
        let a = info("GPU A", Backend::Vulkan, DeviceType::DiscreteGpu);
        let b = info("GPU B", Backend::Vulkan, DeviceType::DiscreteGpu);
        assert!(adapter_rank(&a, false) < adapter_rank(&b, false));
    }

    #[test]
    fn env_value_names_the_adapter_after_trimming_and_ignores_blank() {
        assert_eq!(
            HeadlessAdapter::from_env_value(Some("  RADV ")),
            HeadlessAdapter::Named("RADV".into())
        );
        assert_eq!(
            HeadlessAdapter::from_env_value(Some("   ")),
            HeadlessAdapter::Primary
        );
        assert_eq!(
            HeadlessAdapter::from_env_value(None),
            HeadlessAdapter::Primary
        );
    }

    #[test]
    fn config_defaults_to_the_environment_pin_and_software_overrides_it() {
        assert_eq!(
            HeadlessConfig::new(8, 8).adapter,
            HeadlessAdapter::from_env()
        );
        assert_eq!(
            HeadlessConfig::new(8, 8).software().adapter,
            HeadlessAdapter::Software
        );
        assert_eq!(
            HeadlessConfig::new(8, 8)
                .adapter(HeadlessAdapter::Named("x".into()))
                .adapter,
            HeadlessAdapter::Named("x".into())
        );
    }
}

#[cfg(test)]
mod compositor_config_tests {
    use super::*;
    use std::collections::HashSet;

    fn pipelines(set: &PipelineSet) -> HashSet<Pipeline> {
        set.iter().collect()
    }

    /// Unless told otherwise a context prewarms only the SDF pipeline and
    /// leaves the region budget to `CompositorBuilder`; told, it passes both
    /// on.
    #[test]
    fn config_prewarms_the_minimal_set_and_leaves_the_region_budget_unless_told() {
        let config = HeadlessConfig::new(8, 8);
        assert_eq!(
            pipelines(&config.prewarm),
            pipelines(&PipelineSet::minimal())
        );
        assert_eq!(config.max_backdrop_regions, None);

        let config = config
            .prewarm(PipelineSet::standard())
            .max_backdrop_regions(3);
        assert_eq!(
            pipelines(&config.prewarm),
            pipelines(&PipelineSet::standard())
        );
        assert_eq!(config.max_backdrop_regions, Some(3));
    }

    #[test]
    fn from_renderer_config_forwards_blend_space_atlas_and_backdrop_budget() {
        let rc = crate::backend::RendererConfig::default()
            .with_blend_space(crate::backend::BlendSpace::Srgb)
            .with_glyph_atlas_size(512)
            .with_glyph_atlas_max_size(2048)
            .with_max_backdrop_regions(4);
        let config = HeadlessConfig::from_renderer_config(1600, 1200, &rc).scale_factor(2.0);
        assert_eq!(config.width, 1600);
        assert_eq!(config.height, 1200);
        assert_eq!(config.scale_factor, 2.0);
        assert_eq!(config.format, wgpu::TextureFormat::Rgba8Unorm);
        assert_eq!(config.glyph_atlas, Some((512, 2048)));
        assert_eq!(config.max_backdrop_regions, Some(4));

        let linear = HeadlessConfig::new(8, 8).blend_space(crate::backend::BlendSpace::Linear);
        assert_eq!(linear.format, wgpu::TextureFormat::Rgba8UnormSrgb);

        let clamped = HeadlessConfig::new(8, 8).scale_factor(0.0);
        assert!(clamped.scale_factor > 0.0);
    }

    #[cfg(feature = "png")]
    #[test]
    #[ignore = "requires GPU backend"]
    fn headless_scale_factor_time_submit_and_atomic_save_png() {
        let dir = tempfile::tempdir().expect("tempdir");
        let out_path = dir.path().join("snap.2x.png");
        let partial_path = dir.path().join("snap.2x.png.partial");

        let config = HeadlessConfig::new(160, 120)
            .scale_factor(2.0)
            .blend_space(crate::backend::BlendSpace::Srgb);
        let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("headless context");
        assert_eq!(ctx.scale_factor(), 2.0);
        assert_eq!(ctx.logical_size(), (80.0, 60.0));
        assert_eq!(ctx.blend_space(), crate::backend::BlendSpace::Srgb);

        let quads = [Quad::new()
            .at(10.0, 10.0)
            .size(40.0, 30.0)
            .color(crate::Color::srgb(0.2, 0.6, 0.9))];
        ctx.frame(wgpu::Color::BLACK)
            .time(1.25)
            .quads(&quads)
            .submit()
            .expect("submit");

        let bytes = ctx.to_png().expect("to_png");
        assert!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "valid PNG signature"
        );

        ctx.save_png(&out_path).expect("save_png");
        assert!(out_path.exists(), "output PNG written");
        assert!(!partial_path.exists(), "partial sibling cleaned up");
        let disk = std::fs::read(&out_path).expect("read png");
        assert_eq!(disk, bytes);

        ctx.resize(240, 180).expect("resize");
        assert_eq!(ctx.dimensions(), (240, 180));
        assert_eq!(ctx.logical_size(), (120.0, 90.0));
        let resized = ctx
            .frame(wgpu::Color::BLACK)
            .quads(&quads)
            .render()
            .expect("render resized");
        assert_eq!(resized.len(), 240 * 180 * 4);
    }
}

#[cfg(all(test, not(feature = "text")))]
mod no_text_fidelity_tests {
    use super::*;

    /// A build without the `text` feature still walks text views; the frame
    /// reports the runs it cannot rasterize rather than leaving them out
    /// unannounced.
    #[test]
    #[ignore = "requires GPU backend"]
    fn text_in_a_build_without_text_is_reported_dropped() {
        let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(200, 100)))
            .expect("headless context");
        let mut tree = ViewTree::new(crate::api::View::new().text("Label")).expect("tree");
        tree.compute_layout(200.0, 100.0).expect("layout");

        match ctx.render_view_tree(&tree, wgpu::Color::BLACK) {
            Err(HeadlessError::ContentDropped(report)) => {
                assert_eq!(report.dropped(Dropped::TextFeature), 1, "{report}");
            }
            Err(other) => panic!("expected the text to be reported dropped, got {other}"),
            Ok(_) => panic!("a frame that dropped its text returned its pixels"),
        }

        ctx.allow_dropped(Dropped::TextFeature, "this build has no glyph pipeline");
        ctx.render_view_tree(&tree, wgpu::Color::BLACK)
            .expect("an allowed drop returns the frame");
    }
}
