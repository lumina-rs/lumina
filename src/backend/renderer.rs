//! Core renderer implementation.
//!
//! The [`Renderer`] provides a high-level, "just works" API for applications
//! that want convenient GPU management. It owns the wgpu device, queue, and
//! surface, and delegates all rendering to an internal [`Compositor`].
//!
//! # Architecture
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────┐
//! │                        Renderer                              │
//! │              (convenience wrapper - owns GPU)                │
//! │                                                              │
//! │  • Owns: device, queue, surface, Compositor                 │
//! │  • API: frame().quads().present()                            │
//! │  • API: text("Hello").at(x,y).queue()                       │
//! │  • For: Apps that want "just works"                         │
//! └─────────────────────────────────────────────────────────────┘
//!                               │
//!                               ▼
//! ┌─────────────────────────────────────────────────────────────┐
//! │                       Compositor                             │
//! │              (universal foundation - borrows GPU)            │
//! │                                                              │
//! │  • Owns: Pipelines, render targets, text infrastructure     │
//! │  • Borrows: device, queue (passed to methods)               │
//! │  • For: Game engines, OS shells, advanced users             │
//! └─────────────────────────────────────────────────────────────┘
//! ```
//!
//! # When to Use Renderer vs Compositor
//!
//! Use **Renderer** when:
//! - You want the simplest possible API
//! - Your app owns the window and GPU context
//! - You don't need to share wgpu state with other libraries
//!
//! Use **Compositor** directly when:
//! - You're integrating with a game engine (Bevy, etc.)
//! - You need custom render passes or shared GPU state
//! - You're building an OS compositor or window manager
//!
//! # Example
//!
//! ```no_run
//! # use lumina::Renderer;
//! # fn example(renderer: &mut Renderer, quads: &[lumina::Quad]) -> Result<(), lumina::backend::RenderError> {
//! // Queue text for rendering
//! renderer.text("Score: 100")
//!     .at(10.0, 10.0)
//!     .size(24.0)
//!     .queue();
//!
//! // Render frame
//! renderer.frame(wgpu::Color::BLACK, 0.0)?
//!     .quads(quads)
//!     .present()?;
//! # Ok(())
//! # }
//! ```

#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]

use std::sync::Arc;

use crate::CursorPosition;
#[cfg(any(feature = "devtools", feature = "profiler"))]
use crate::api::Quad;
use crate::api::{ForeignTextureError, ForeignTextureId};
use crate::backend::allocate::{self, OverDeviceLimit};
use crate::backend::readback::TextureReadback;
use crate::backend::screenshot::{Screenshot, ScreenshotError};
use crate::backend::textures::TextureManager;
#[cfg(feature = "text")]
use crate::compositor::TextBuilder as CompositorTextBuilder;
use crate::compositor::{Compositor, CompositorBuilder, CompositorError, FeedbackConfig};
use crate::layout::InteractionContext;

use super::frame_scene::FrameScene;

mod config;
mod frame;

#[cfg(target_arch = "wasm32")]
pub(crate) use config::select_alpha_mode;
pub use config::{PresentationMode, RenderError, RendererConfig, SurfaceFailure};
pub use frame::Frame;

/// Backing presentation target for a [`Renderer`]: either a live window
/// swapchain or an offscreen texture that supports screenshot readback without
/// a display surface.
enum RenderSurface<'window> {
    Window {
        surface: wgpu::Surface<'window>,
        caps: wgpu::SurfaceCapabilities,
    },
    Offscreen {
        target: crate::backend::render_targets::RenderTarget,
    },
    /// Surface has been released via [`Renderer::release_surface`] while
    /// keeping the GPU device, compositor, glyph atlas, and textures alive.
    Detached,
}

/// Output texture held by a [`Frame`] until [`Frame::present`].
enum FrameOutput {
    Surface(wgpu::SurfaceTexture),
    Offscreen,
}

/// The main renderer that manages GPU state and rendering.
///
/// Renderer is a convenience wrapper that owns the GPU context (device, queue,
/// surface) and delegates all rendering to an internal [`Compositor`]. Use this
/// when you want the simplest possible API and your app owns the window.
///
/// For advanced use cases (game engine integration, custom render passes), use
/// [`Compositor`] directly.
///
/// # Example
///
/// ```no_run
/// # use lumina::Renderer;
/// # async fn example() -> Result<(), lumina::backend::RenderError> {
/// # let window: std::sync::Arc<winit::window::Window> = todo!();
/// let mut renderer = Renderer::new(window, 800, 600).await?;
///
/// // Queue text (rendered automatically in present())
/// renderer.text("Hello, World!")
///     .at(100.0, 50.0)
///     .size(24.0)
///     .queue();
///
/// // Render frame
/// renderer.frame(wgpu::Color::BLACK, 0.0)?
///     .quads(&[])
///     .present()?;
/// # Ok(())
/// # }
/// ```
pub struct Renderer<'window> {
    // GPU ownership (Arc for sharing with Compositor)
    #[allow(dead_code)]
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: std::sync::Arc<wgpu::Device>,
    queue: std::sync::Arc<wgpu::Queue>,
    surface: RenderSurface<'window>,
    surface_config: wgpu::SurfaceConfiguration,
    /// Format used for render pass views (sRGB for SDR, Rgba16Float/Rgb10a2Unorm for HDR).
    render_format: wgpu::TextureFormat,

    /// The display the tonemap pass encodes for: the negotiated surface's
    /// encoding and where the OS puts SDR white.
    #[cfg(feature = "hdr")]
    display: crate::api::DisplayTarget,
    /// Color gamut requested via [`RendererConfig::color_gamut`].
    requested_color_gamut: crate::api::ColorGamut,
    /// Color gamut actually active on the current swapchain (may fall back to
    /// [`ColorGamut::Srgb`](crate::ColorGamut::Srgb) on sRGB-only surfaces).
    active_color_gamut: crate::api::ColorGamut,

    // Delegate all rendering to Compositor
    compositor: Compositor,

    // Texture management
    textures: TextureManager,

    // Renderer-specific state
    presentation_mode: PresentationMode,
    /// Whether the caller requested a transparent surface (`RendererConfig::transparent`).
    transparent: bool,
    // The window's: physical window pixels per logical pixel.
    scale_factor: f32,
    // Rendered pixels per window pixel: 1 unless the window is longer than
    // the device's textures, when the frame renders smaller and the surface
    // presents it scaled to the window (`allocate::fit_frame`).
    render_fit: f32,
    // The window's size in physical pixels, before the fit.
    window_size: (u32, u32),
    // A resize the device refused although its size was fitted to it, which
    // only a fit bug can cause: it fails every frame until a resize succeeds.
    resize_refusal: Option<OverDeviceLimit>,

    // Late-latching cursor position for cursor-relative effects
    cursor: CursorPosition,

    // Interaction state for ViewTrees (hover, focus, pressed, animations).
    // Managed internally by Renderer - users don't need to worry about it.
    interaction_state: InteractionContext,

    // The design tokens views resolve against; its motion profile is the
    // transition for interactive views that don't set their own.
    design_tokens: crate::DesignTokens,
    // The `time` of the last `frame()`, from which the next frame's `dt` is
    // taken for the verbs that lay a tree out themselves.
    last_frame_time: Option<f64>,
    // Trees explicitly laid out via `Renderer::layout_view_tree` since the last
    // `Frame::present()`, keyed by `(tree_ptr, rebuild_counter, width_bits, height_bits)`.
    // Lets `Frame::view_tree` / `animated_view_tree` skip a redundant second
    // layout pass (and avoid double-stepping size springs) when the caller
    // already ran `layout_view_tree` before `frame()`.
    laid_out_this_frame: Vec<(usize, u64, u32, u32)>,

    // Text measurer for ViewTree layout in builds without the `text` feature,
    // installed via `set_text_measurer`. Text builds measure with the
    // compositor's internal text renderer instead.
    #[cfg(not(feature = "text"))]
    text_measurer: Option<Box<dyn crate::layout::TextMeasurer>>,

    // The system's display preferences as last read, and the app's overrides
    // over them.
    preferences: crate::platform::preferences::PreferenceState,

    // Where the system's preferences come from and how a change to them is
    // announced. `None` for offscreen/headless renderers so captures stay
    // deterministic and do not query or watch OS preference services.
    preference_source: Option<crate::platform::preferences::PreferenceSource>,

    // Whether glyph dilation was left to the platform, so that on the web
    // it follows the page the canvas sits in.
    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    dilation_follows_page: bool,

    // Active window integration driver (winit on native, browser canvas on
    // wasm32, host-supplied PlatformBackend for embedded rendering, or None
    // for headless/raw surfaces).
    window_driver: super::window_driver::WindowDriver,

    // A screenshot was requested and the next presented frame should copy
    // itself out of the swapchain (see `request_screenshot`).
    screenshot_pending: bool,

    // The result of the most recent capture, held until `take_screenshot`.
    screenshot_result: Option<Result<Screenshot, ScreenshotError>>,

    // On wasm32, WebGPU buffer mapping is strictly asynchronous: the readback
    // future populates this slot once `map_async` resolves and requests a redraw
    // so callers polling `take_screenshot` on the next frame collect it.
    #[cfg(target_arch = "wasm32")]
    screenshot_async_result:
        std::rc::Rc<std::cell::RefCell<Option<Result<Screenshot, ScreenshotError>>>>,

    // On-demand font fallback (opt-in via `enable_font_fallback_with`).
    // Fetches font slices for codepoints that shape to `.notdef`; arrivals
    // are applied at frame start, missing coverage reported at frame end.
    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    font_fallback: Option<crate::web::WebFontFallback>,

    /// HDR intermediate render target (Rgba16Float).
    /// All compositor rendering goes here, then tone mapping writes to the swapchain.
    #[cfg(feature = "hdr")]
    hdr_intermediate: crate::backend::render_targets::RenderTarget,

    /// Bloom and tone mapping from the intermediate to the swapchain, with
    /// the HDR and bloom configuration that drives them.
    #[cfg(feature = "hdr")]
    hdr_resolve: crate::backend::HdrResolve,

    /// Wide-gamut SDR intermediate (`Rgba16Float`) and gamut-resolve pass,
    /// allocated only when a non-HDR renderer negotiates Display P3 / wide-gamut
    /// output. `None` on standard sRGB surfaces (zero extra memory or passes).
    #[cfg(not(feature = "hdr"))]
    wide_gamut: Option<WideGamutStage>,

    /// Pre-render callbacks invoked before each frame.
    /// Foreign renderers use these to encode GPU commands that produce the
    /// content their foreign textures show.
    pre_render_callbacks:
        Vec<Box<dyn FnMut(&wgpu::Device, &wgpu::Queue) -> Option<wgpu::CommandBuffer>>>,

    /// Overlay content a developer tool pushed for the next frame, drained by
    /// [`Frame::present`]. The pulled counterpart is
    /// [`Frame::add_render_data`]; this exists because a tool outside the app —
    /// the [`AppLoop`](crate::app_loop::AppLoop) inspector — has no access to
    /// the frame chain the app owns through `present()`.
    #[cfg(feature = "devtools")]
    devtools_overlay: Option<DevtoolsOverlay>,
    /// One-frame profiler overlay pushed via [`Renderer::push_profiler_overlay`],
    /// kept separate from `devtools_overlay` so the F9 profiler and F12
    /// inspector coexist cleanly.
    #[cfg(feature = "profiler")]
    profiler_overlay: Option<ProfilerOverlay>,
    /// What the last presented frame dropped or drew approximately.
    last_fidelity: crate::compositor::FidelityReport,
    /// Deferred resize from `WindowEvent::Resized`, coalesced until the next
    /// frame begins so rapid OS resize events trigger at most one swapchain
    /// configure and target resize per rendered frame.
    pending_resize: Option<(u32, u32)>,
    /// Whether transactional presentation (`CAMetalLayer.presentsWithTransaction`
    /// on macOS) is currently enabled on the active surface. Cached here so
    /// steady-state per-event sync skips redundant platform calls.
    transactional_present: bool,
    /// Active native macOS window chrome configuration (re-applied when a
    /// window attaches in `set_window`, and its traffic-light inset is
    /// refreshed on `Resized` / `ScaleFactorChanged`).
    macos_chrome: Option<crate::api::MacosWindowChrome>,
}

/// Wide-gamut SDR intermediate and resolve pipeline owned by [`Renderer`] when
/// the `hdr` feature is off and a Display P3 / scRGB SDR surface is active.
#[cfg(not(feature = "hdr"))]
struct WideGamutStage {
    intermediate: crate::backend::render_targets::RenderTarget,
    resolve: crate::backend::pipelines::GamutResolvePipeline,
    encoding: crate::backend::pipelines::GamutOutputEncoding,
}

/// One frame's pushed developer-tool overlay: drawn above the app's own
/// content, then discarded. `text` is dropped in builds without the `text`
/// feature, which have nothing to render it with.
#[cfg(feature = "devtools")]
struct DevtoolsOverlay {
    quads: Vec<Quad>,
    #[cfg(feature = "text")]
    text: Vec<crate::layout::PositionedText>,
}

/// One frame's pushed profiler overlay: quads plus pre-formatted label lines.
#[cfg(feature = "profiler")]
struct ProfilerOverlay {
    quads: Vec<Quad>,
    #[cfg(feature = "text")]
    lines: Option<(String, String)>,
    #[cfg(feature = "text")]
    text_layout: crate::compositor::profiler::overlay::OverlayTextLayout,
}

/// The first size of the renderer's quad and text instance buffers, in
/// instances; each grows within the frame that outgrows it.
const INITIAL_INSTANCE_CAPACITY: usize = 1024;

/// Measures all text as zero-size.
///
/// The layout fallback in builds without the `text` feature when no measurer
/// has been installed via [`Renderer::set_text_measurer`]: there are no glyph
/// metrics to measure with, so `Text` views take no space. Logs once so a
/// collapsed layout can be traced to the missing measurer.
#[cfg(not(feature = "text"))]
struct ZeroTextMeasurer;

#[cfg(not(feature = "text"))]
impl crate::layout::TextMeasurer for ZeroTextMeasurer {
    fn measure_text(
        &mut self,
        text: &str,
        _font_size: f32,
        _line_height: f32,
        _max_width: Option<f32>,
        _font_weight: Option<u16>,
        _font_family: Option<&str>,
    ) -> (f32, f32) {
        if !text.is_empty() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::debug!(
                    "Text views measured as zero-size: this build has no `text` feature and \
                     no measurer was installed. Call Renderer::set_text_measurer with your \
                     pre-rendered text metrics to lay them out at their true size."
                );
            });
        }
        (0.0, 0.0)
    }
}

/// The display a freshly negotiated surface presents to: `encoding` as
/// negotiated, and SDR white where the OS reports it for an HDR display
/// (Windows and macOS do; Linux does not yet), else the encoding's reference
/// white.
#[cfg(feature = "hdr")]
fn display_target(
    surface: &wgpu::Surface<'_>,
    adapter: &wgpu::Adapter,
    encoding: crate::api::DisplayEncoding,
) -> crate::api::DisplayTarget {
    let mut display = crate::api::DisplayTarget::new(encoding);
    if encoding.is_hdr()
        && let Some(sdr_white) = surface
            .display_hdr_info(adapter)
            .luminance
            .and_then(|luminance| luminance.sdr_white_nits)
            .filter(|nits| nits.is_finite() && *nits > 0.0)
    {
        display.sdr_white_nits = sdr_white;
    }
    display
}

/// Chooses a swapchain format from `formats` that can render through views of
/// `expected` without recompiling SDR compositor pipelines.
///
/// Prefers an exact match (`view_formats` empty), falling back to the
/// sRGB/UNORM counterpart with `expected` requested as a view format.
#[cfg(any(not(feature = "hdr"), test))]
fn select_compatible_surface_format(
    formats: &[wgpu::TextureFormat],
    expected: wgpu::TextureFormat,
) -> Result<(wgpu::TextureFormat, Vec<wgpu::TextureFormat>), RenderError> {
    if formats.contains(&expected) {
        return Ok((expected, Vec::new()));
    }
    let counterpart = if expected.has_srgb_suffix() {
        expected.remove_srgb_suffix()
    } else {
        expected.add_srgb_suffix()
    };
    if counterpart != expected && formats.contains(&counterpart) {
        return Ok((counterpart, vec![expected]));
    }
    Err(RenderError::IncompatibleSurfaceFormat { expected })
}

impl<'window> Renderer<'window> {
    /// Creates a new renderer attached to a window.
    ///
    /// The renderer is created with text support enabled by default.
    ///
    /// # Errors
    /// Returns an error if GPU initialization fails.
    pub async fn new(
        window: impl Into<wgpu::SurfaceTarget<'window>>,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        Self::with_presentation_mode(window, width, height, PresentationMode::default()).await
    }

    /// Creates a new renderer with feedback support enabled.
    ///
    /// Use this when you want to create visualizations with feedback effects
    /// (trails, tunnels, warp distortions). After creation, call
    /// [`enable_feedback`](Self::enable_feedback) to activate effects.
    ///
    /// # Errors
    /// Returns an error if GPU initialization fails.
    pub async fn new_with_feedback(
        window: impl Into<wgpu::SurfaceTarget<'window>>,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        Self::with_options(window, width, height, PresentationMode::default(), true).await
    }

    /// Creates a new renderer with a specific presentation mode.
    ///
    /// The default `PresentationMode::Mailbox` is suitable for most apps.
    /// Use `PresentationMode::Vsync` for strict frame pacing if needed.
    ///
    /// # Errors
    /// Returns an error if GPU initialization fails.
    pub async fn with_presentation_mode(
        window: impl Into<wgpu::SurfaceTarget<'window>>,
        width: u32,
        height: u32,
        presentation_mode: PresentationMode,
    ) -> Result<Self, RenderError> {
        Self::with_options(window, width, height, presentation_mode, false).await
    }

    /// Creates a new renderer with full control over options.
    ///
    /// # Arguments
    /// * `window` - The window to attach to
    /// * `width` - Initial width in physical pixels
    /// * `height` - Initial height in physical pixels
    /// * `presentation_mode` - Frame presentation mode
    /// * `enable_feedback` - Whether to enable feedback effects support
    ///
    /// # Errors
    /// Returns an error if GPU initialization fails.
    pub async fn with_options(
        window: impl Into<wgpu::SurfaceTarget<'window>>,
        width: u32,
        height: u32,
        presentation_mode: PresentationMode,
        enable_feedback: bool,
    ) -> Result<Self, RenderError> {
        let config = RendererConfig {
            presentation_mode,
            enable_feedback,
            ..RendererConfig::default()
        };
        Self::with_config(window, width, height, config).await
    }

    /// Creates a new renderer with full configuration control.
    ///
    /// Use [`RendererConfig`] to customize atlas sizes, presentation mode,
    /// and feedback support.
    ///
    /// # Errors
    /// Returns an error if GPU initialization fails.
    pub async fn with_config(
        window: impl Into<wgpu::SurfaceTarget<'window>>,
        width: u32,
        height: u32,
        config: RendererConfig,
    ) -> Result<Self, RenderError> {
        let presentation_mode = config.presentation_mode;
        let enable_feedback = config.enable_feedback;
        let _span = tracing::info_span!(
            "Renderer::init",
            width,
            height,
            ?presentation_mode,
            enable_feedback
        )
        .entered();
        // Started before the device is created, so the Linux portal answers
        // while the GPU starts rather than after it.
        let preference_source = crate::platform::preferences::PreferenceSource::start();
        let (instance, mut adapter) = Self::acquire_instance_and_adapter(None).await?;

        let surface = instance.create_surface(window)?;
        if !adapter.is_surface_supported(&surface) {
            adapter = instance
                .request_adapter(&Self::high_perf_adapter_options(Some(&surface)))
                .await
                .map_err(|_| RenderError::AdapterRequest)?;
        }

        // Request GPU features. When gpu-profiler is enabled, request the
        // timestamp features we actually use. We use encoder-level queries
        // (write_timestamp on CommandEncoder), NOT pass-level timestamps.
        // Requesting TIMESTAMP_QUERY_INSIDE_PASSES can change how Metal
        // configures render pass descriptors, causing visual artifacts.
        let (device, queue) = Self::request_device(&adapter).await?;

        Self::configure_and_assemble(
            instance,
            adapter,
            device,
            queue,
            surface,
            width,
            height,
            config,
            Some(preference_source),
            #[cfg(feature = "text")]
            None,
        )
    }

    /// Configures a window [`wgpu::Surface`] and constructs the compositor and
    /// renderer around an already-acquired GPU device.
    #[allow(clippy::too_many_arguments)]
    fn configure_and_assemble(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
        device: std::sync::Arc<wgpu::Device>,
        queue: std::sync::Arc<wgpu::Queue>,
        surface: wgpu::Surface<'window>,
        width: u32,
        height: u32,
        config: RendererConfig,
        preference_source: Option<crate::platform::preferences::PreferenceSource>,
        #[cfg(feature = "text")] prebuilt_text_renderer: Option<crate::text::TextRenderer>,
    ) -> Result<Self, RenderError> {
        let presentation_mode = config.presentation_mode;

        // Configure the surface
        let surface_caps = surface.get_capabilities(&adapter);

        // When HDR is enabled, negotiate the best HDR-capable surface format
        // (falling back to Display P3 when requested, then sRGB).
        #[cfg(feature = "hdr")]
        let negotiation = {
            if !config.blend_space.is_linear() {
                tracing::warn!(
                    "BlendSpace::Srgb is SDR-only; the HDR surface path blends \
                     linearly by definition — falling back to BlendSpace::Linear"
                );
            }
            let negotiation = crate::backend::render_targets::negotiate_hdr_surface_with_options(
                &surface_caps,
                config.color_gamut,
                config.transparent,
            );
            tracing::info!(
                surface_format = ?negotiation.surface_format,
                color_space = ?negotiation.color_space,
                encoding = ?negotiation.encoding,
                "HDR surface negotiation"
            );
            negotiation
        };
        #[cfg(feature = "hdr")]
        let (surface_format, render_format, color_space) = (
            negotiation.surface_format,
            negotiation.render_format,
            negotiation.color_space,
        );
        #[cfg(feature = "hdr")]
        let display = display_target(&surface, &adapter, negotiation.encoding);
        #[cfg(feature = "hdr")]
        let active_color_gamut = if negotiation.encoding.is_wide_gamut() {
            crate::api::ColorGamut::DisplayP3
        } else {
            crate::api::ColorGamut::Srgb
        };

        #[cfg(not(feature = "hdr"))]
        let sdr_negotiation = {
            if config.color_gamut.is_wide() && !config.blend_space.is_linear() {
                tracing::warn!(
                    "BlendSpace::Srgb is sRGB-only; wide-gamut Display P3 composites \
                     in linear extended sRGB — falling back to BlendSpace::Linear"
                );
            }
            let negotiation = crate::backend::render_targets::negotiate_sdr_surface(
                &surface_caps,
                config.color_gamut,
                config.blend_space,
                config.transparent,
            );
            if config.color_gamut.is_wide() {
                tracing::info!(
                    requested = ?config.color_gamut,
                    active = ?negotiation.color_gamut,
                    surface_format = ?negotiation.surface_format,
                    render_format = ?negotiation.render_format,
                    color_space = ?negotiation.color_space,
                    "Wide-gamut SDR surface negotiation"
                );
            }
            negotiation
        };
        #[cfg(not(feature = "hdr"))]
        let (surface_format, render_format, color_space, active_color_gamut, resolve_encoding) = (
            sdr_negotiation.surface_format,
            sdr_negotiation.render_format,
            sdr_negotiation.color_space,
            sdr_negotiation.color_gamut,
            sdr_negotiation.resolve_encoding,
        );

        // Select the best available present mode
        let actual_present_mode = presentation_mode.select_best(&surface_caps);

        // COPY_SRC lets `request_screenshot` read the presented frame back, and
        // COPY_DST lets `finalize_scene_to_target` DMA-copy the composed scene
        // straight into the swapchain instead of running a fullscreen shader.
        let surface_usage =
            super::select_surface_usage(adapter.get_info().backend, surface_caps.usages);

        let fit = allocate::fit_frame(width, height, allocate::max_texture_side(&device));
        let surface_config = wgpu::SurfaceConfiguration {
            usage: surface_usage,
            format: surface_format,
            width: fit.width,
            height: fit.height,
            present_mode: actual_present_mode,
            alpha_mode: config::select_alpha_mode(&surface_caps.alpha_modes, config.transparent),
            view_formats: if render_format != surface_format {
                vec![render_format]
            } else {
                vec![]
            },
            desired_maximum_frame_latency: super::MAX_FRAME_LATENCY,
            color_space,
        };
        surface.configure(&device, &surface_config);

        Self::assemble(
            instance,
            adapter,
            device,
            queue,
            RenderSurface::Window {
                surface,
                caps: surface_caps,
            },
            surface_config,
            render_format,
            active_color_gamut,
            #[cfg(feature = "hdr")]
            display,
            #[cfg(not(feature = "hdr"))]
            resolve_encoding,
            fit,
            (width, height),
            config,
            preference_source,
            #[cfg(feature = "text")]
            prebuilt_text_renderer,
        )
    }

    fn high_perf_adapter_options<'a>(
        compatible_surface: Option<&'a wgpu::Surface<'a>>,
    ) -> wgpu::RequestAdapterOptions<'a, 'a> {
        wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }
    }

    /// Creates a [`wgpu::Instance`] and acquires a high-performance adapter,
    /// trying [`wgpu::Backends::PRIMARY`] first (or `WGPU_BACKEND` if set) and
    /// falling back to [`wgpu::Backends::SECONDARY`] only when no primary
    /// adapter is available.
    async fn acquire_instance_and_adapter(
        secondary_display: Option<Box<dyn wgpu::wgt::WgpuHasDisplayHandle>>,
    ) -> Result<(wgpu::Instance, wgpu::Adapter), RenderError> {
        let (instance, allow_fallback) = super::primary_instance();
        let opts = Self::high_perf_adapter_options(None);
        match instance.request_adapter(&opts).await {
            Ok(adapter) => Ok((instance, adapter)),
            Err(_) if allow_fallback => {
                let fallback = super::secondary_instance(secondary_display);
                let adapter = fallback
                    .request_adapter(&opts)
                    .await
                    .map_err(|_| RenderError::AdapterRequest)?;
                Ok((fallback, adapter))
            }
            Err(_) => Err(RenderError::AdapterRequest),
        }
    }

    async fn request_device(
        adapter: &wgpu::Adapter,
    ) -> Result<(std::sync::Arc<wgpu::Device>, std::sync::Arc<wgpu::Queue>), RenderError> {
        #[allow(unused_mut)]
        let mut required_features = wgpu::Features::empty();
        #[cfg(feature = "gpu-profiler")]
        {
            if adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
                required_features |= wgpu::Features::TIMESTAMP_QUERY;
            }
        }

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Lumina Device"),
                required_features,
                required_limits: super::device_limits(adapter),
                default_queue: wgpu::QueueDescriptor::default(),
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        // wgpu::Device is !Send + !Sync on wasm32; shared cross-platform signature keeps Arc.
        #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
        let device = std::sync::Arc::new(device);
        Ok((device, std::sync::Arc::new(queue)))
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
        device: std::sync::Arc<wgpu::Device>,
        queue: std::sync::Arc<wgpu::Queue>,
        surface: RenderSurface<'window>,
        surface_config: wgpu::SurfaceConfiguration,
        render_format: wgpu::TextureFormat,
        active_color_gamut: crate::api::ColorGamut,
        #[cfg(feature = "hdr")] display: crate::api::DisplayTarget,
        #[cfg(not(feature = "hdr"))] resolve_encoding: Option<
            crate::backend::pipelines::GamutOutputEncoding,
        >,
        fit: allocate::FrameFit,
        window_size: (u32, u32),
        config: RendererConfig,
        preference_source: Option<crate::platform::preferences::PreferenceSource>,
        #[cfg(feature = "text")] prebuilt_text_renderer: Option<crate::text::TextRenderer>,
    ) -> Result<Self, RenderError> {
        let presentation_mode = config.presentation_mode;
        let transparent = config.transparent;
        let enable_feedback = config.enable_feedback;
        let requested_color_gamut = config.color_gamut;

        // Prewarm only the core pipelines (SDF + Text; Blit and StyledText
        // compile alongside them on native worker threads). Backdrop/glass
        // pipelines (Kawase, Material, DualFilter) compile lazily on first use
        // so apps that do not draw glass on frame 1 skip them at startup.
        let mut builder = CompositorBuilder::new()
            .prewarm(crate::backend::pipelines::PipelineSet::core())
            .size(fit.width, fit.height)
            .scale(fit.factor) // The window's scale joins it in set_scale_factor()
            .buffer_capacity(INITIAL_INSTANCE_CAPACITY);

        // Renderer always has text support
        #[cfg(all(target_arch = "wasm32", feature = "text"))]
        let dilation_follows_page = config.glyph_dilation.is_none();
        #[cfg(feature = "text")]
        {
            builder = builder
                .with_text()
                .glyph_hinting(
                    config
                        .glyph_hinting
                        .unwrap_or_else(crate::text::GlyphHinting::platform),
                )
                .glyph_dilation(
                    config
                        .glyph_dilation
                        .unwrap_or_else(crate::text::GlyphDilation::platform),
                )
                .glyph_contrast(
                    config
                        .glyph_contrast
                        .unwrap_or_else(crate::text::GlyphContrast::platform),
                );
        }

        if enable_feedback {
            builder = builder.with_feedback();
        }

        // Apply atlas config from RendererConfig
        if let Some(size) = config.glyph_atlas_size {
            builder = builder.glyph_atlas_size(size);
        }
        if let Some(max_size) = config.glyph_atlas_max_size {
            builder = builder.glyph_atlas_max_size(max_size);
        }
        if let Some(max_size) = config.sdf_atlas_max_size {
            builder = builder.sdf_atlas_max_size(max_size);
        }
        if let Some(max_regions) = config.max_backdrop_regions {
            builder = builder.max_backdrop_regions(max_regions);
        }

        // When HDR or wide-gamut Display P3 is active, the compositor uses
        // Rgba16Float so out-of-sRGB and HDR channels survive blending unclipped.
        #[cfg(feature = "hdr")]
        let compositor_fmt = crate::backend::render_targets::compositor_format(render_format);
        #[cfg(not(feature = "hdr"))]
        let compositor_fmt = if resolve_encoding.is_some() {
            wgpu::TextureFormat::Rgba16Float
        } else {
            crate::backend::render_targets::compositor_format(render_format)
        };
        let mut compositor = builder.build_with_text_renderer(
            device.clone(),
            queue.clone(),
            compositor_fmt,
            #[cfg(feature = "text")]
            prebuilt_text_renderer,
        )?;
        let initial_preferences = preference_source
            .as_ref()
            .map(crate::platform::preferences::PreferenceSource::first_reading)
            .unwrap_or_default();
        let preferences = crate::platform::preferences::PreferenceState::new(initial_preferences);
        compositor.set_preferences(preferences.effective());
        compositor.set_surface_alpha_mode(surface_config.alpha_mode);

        // Enable automatic occlusion culling by default
        // This automatically skips rendering quads that are fully hidden behind opaque quads
        compositor.enable_occlusion_culling();

        let textures = TextureManager::new(&device);

        // HDR: create Rgba16Float intermediate target and tone mapping pipeline.
        #[cfg(feature = "hdr")]
        let hdr_intermediate = crate::backend::render_targets::RenderTarget::new(
            &device,
            fit.width,
            fit.height,
            wgpu::TextureFormat::Rgba16Float,
            Some("Lumina HDR Intermediate"),
        )
        .map_err(CompositorError::from)?;
        #[cfg(feature = "hdr")]
        let hdr_config =
            if display.is_hdr() || display.encoding == crate::api::DisplayEncoding::DisplayP3 {
                // HDR or Display P3 swapchain detected — default to Passthrough so
                // wide-gamut and HDR values reach the display unclipped (ACES clips
                // negative linear sRGB channels used by Display P3).
                crate::api::HdrConfig {
                    operator: crate::api::ToneMapOperator::Passthrough,
                    ..Default::default()
                }
            } else {
                crate::api::HdrConfig::default()
            };
        #[cfg(feature = "hdr")]
        let mut hdr_resolve =
            crate::backend::HdrResolve::new(&device, render_format, display, hdr_config);
        #[cfg(feature = "hdr")]
        hdr_resolve.set_alpha_mode(surface_config.alpha_mode);

        #[cfg(not(feature = "hdr"))]
        let wide_gamut = match resolve_encoding {
            Some(encoding) => Some(WideGamutStage {
                intermediate: crate::backend::render_targets::RenderTarget::new(
                    &device,
                    fit.width,
                    fit.height,
                    wgpu::TextureFormat::Rgba16Float,
                    Some("Lumina Wide-Gamut Intermediate"),
                )
                .map_err(CompositorError::from)?,
                resolve: crate::backend::pipelines::GamutResolvePipeline::new(
                    &device,
                    render_format,
                ),
                encoding,
            }),
            None => None,
        };

        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            surface,
            surface_config,
            render_format,
            #[cfg(feature = "hdr")]
            display,
            requested_color_gamut,
            active_color_gamut,
            compositor,
            textures,
            presentation_mode,
            transparent,
            scale_factor: 1.0,
            render_fit: fit.factor,
            window_size,
            resize_refusal: None,
            cursor: CursorPosition::new(),
            interaction_state: InteractionContext::new(),
            design_tokens: crate::DesignTokens::default(),
            last_frame_time: None,
            laid_out_this_frame: Vec::new(),
            #[cfg(not(feature = "text"))]
            text_measurer: None,
            preferences,
            preference_source,
            #[cfg(all(target_arch = "wasm32", feature = "text"))]
            dilation_follows_page,
            window_driver: super::window_driver::WindowDriver::none(),
            screenshot_pending: false,
            screenshot_result: None,
            #[cfg(target_arch = "wasm32")]
            screenshot_async_result: std::rc::Rc::new(std::cell::RefCell::new(None)),
            #[cfg(all(target_arch = "wasm32", feature = "text"))]
            font_fallback: None,
            #[cfg(feature = "hdr")]
            hdr_intermediate,
            #[cfg(feature = "hdr")]
            hdr_resolve,
            #[cfg(not(feature = "hdr"))]
            wide_gamut,
            pre_render_callbacks: Vec::new(),
            #[cfg(feature = "devtools")]
            devtools_overlay: None,
            #[cfg(feature = "profiler")]
            profiler_overlay: None,
            last_fidelity: crate::compositor::FidelityReport::default(),
            pending_resize: None,
            transactional_present: false,
            macos_chrome: None,
        })
    }

    /// Sets the window reference for cursor/IME feedback in `dispatch_event`.
    ///
    /// This is set automatically by [`create_window`](Renderer::create_window) and
    /// [`from_arc_window`](Renderer::from_arc_window). Only needed when using
    /// [`Renderer::new`] directly (e.g., on WASM where you create the window separately).
    ///
    /// Calling `set_window` again with the same `Arc<Window>` is idempotent and
    /// preserves any attached accessibility bridge, mobile IME/activity handles,
    /// and driver state instead of recreating the driver from scratch.
    pub fn set_window(&mut self, window: Arc<winit::window::Window>) {
        #[cfg(not(target_arch = "wasm32"))]
        let same_window = matches!(
            &self.window_driver,
            super::window_driver::WindowDriver::Winit(driver)
                if Arc::ptr_eq(&driver.window, &window)
        );
        #[cfg(target_arch = "wasm32")]
        let same_window = matches!(
            &self.window_driver,
            super::window_driver::WindowDriver::Web(driver)
                if Arc::ptr_eq(&driver.window, &window)
        );

        if same_window {
            if let Some(chrome) = self.macos_chrome.as_ref() {
                self.window_driver.apply_macos_chrome(chrome);
            }
            return;
        }

        self.transactional_present = false;
        #[cfg(target_os = "ios")]
        if lumina_ios_platform::attach_to_window_scene(window.as_ref()) {
            let new_size = window.inner_size();
            if new_size.width > 0 && new_size.height > 0 {
                self.resize(new_size.width, new_size.height);
            }
        }
        if let Some(source) = self.preference_source.as_mut() {
            source.watch(&window);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.window_driver = super::window_driver::WindowDriver::Winit(Box::new(
                super::window_driver::WinitDriver::new(window),
            ));
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.window_driver = super::window_driver::WindowDriver::Web(Box::new(
                super::window_driver::WebDriver::new(window),
            ));
        }
        // A landed image decode has to ask for the frame that shows it.
        if let Some(waker) = self.window_driver.redraw_waker() {
            self.textures.set_redraw_waker(waker);
        } else {
            self.textures.clear_redraw_waker();
        }
        // Font fallback may have been enabled before the window existed
        // (setup callbacks often run first) — its wake-on-arrival hook
        // needs the window, so (re)install it now.
        #[cfg(all(target_arch = "wasm32", feature = "text"))]
        {
            self.install_font_fallback_redraw_hook();
            self.follow_page_font_smoothing();
        }
        if let Some(chrome) = self.macos_chrome.as_ref() {
            self.window_driver.apply_macos_chrome(chrome);
        }
    }

    /// Attaches a host-supplied [`PlatformBackend`](crate::backend::PlatformBackend)
    /// to this renderer.
    ///
    /// Use this when you constructed the renderer from a foreign
    /// `raw-window-handle` surface via [`Renderer::new`] or
    /// [`Renderer::with_config`] and want cursor updates, IME activation and
    /// caret positioning, resize negotiation ([`request_inner_size`](Self::request_inner_size)),
    /// screen origin queries ([`window_content_origin`](Self::window_content_origin)),
    /// and redraw wakeups routed to the host window.
    ///
    /// For creating the surface from the backend in one step, see
    /// [`with_platform_backend`](Self::with_platform_backend).
    pub fn set_platform_backend(&mut self, backend: Box<dyn crate::backend::PlatformBackend>) {
        self.transactional_present = false;
        let scale = backend.scale_factor() as f32;
        if scale.is_finite() && scale > 0.0 {
            self.set_scale_factor(scale);
        }
        if let Some(source) = self.preference_source.as_mut() {
            source.unwatch();
        }
        self.window_driver = super::window_driver::WindowDriver::Backend(
            super::window_driver::BackendDriver::new(backend),
        );
        if let Some(waker) = self.window_driver.redraw_waker() {
            self.textures.set_redraw_waker(waker);
        } else {
            self.textures.clear_redraw_waker();
        }
    }

    /// Returns the window-system capabilities supported by the currently
    /// attached window or [`PlatformBackend`](crate::backend::PlatformBackend).
    ///
    /// For headless renderers or raw surfaces with no attached driver, all
    /// capabilities are `false`.
    pub fn platform_capabilities(&self) -> crate::backend::PlatformCapabilities {
        self.window_driver.capabilities()
    }

    /// Returns a shared reference to the attached
    /// [`PlatformBackend`](crate::backend::PlatformBackend), if one was
    /// installed via [`set_platform_backend`](Self::set_platform_backend) or
    /// [`with_platform_backend`](Self::with_platform_backend).
    pub fn platform_backend(&self) -> Option<&dyn crate::backend::PlatformBackend> {
        self.window_driver.backend()
    }

    /// Returns a mutable reference to the attached
    /// [`PlatformBackend`](crate::backend::PlatformBackend), if one was
    /// installed via [`set_platform_backend`](Self::set_platform_backend) or
    /// [`with_platform_backend`](Self::with_platform_backend).
    pub fn platform_backend_mut(&mut self) -> Option<&mut dyn crate::backend::PlatformBackend> {
        self.window_driver.backend_mut()
    }

    /// Draws text as the page around the window's canvas draws its own
    /// where glyph dilation was left to the platform: a page that turns
    /// font smoothing off gets undilated text. Read once, when the window
    /// is set; an app that chose a dilation keeps it.
    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    fn follow_page_font_smoothing(&mut self) {
        use winit::platform::web::WindowExtWebSys;
        if !self.dilation_follows_page {
            return;
        }
        let Some(canvas) = self
            .window_driver
            .winit_window()
            .and_then(|window| window.canvas())
        else {
            return;
        };
        let [webkit, moz] = crate::web::font_smoothing::of(&canvas);
        self.compositor
            .set_glyph_dilation(crate::text::GlyphDilation::platform().on_a_page(&webkit, &moz));
    }

    /// Window regions obscured by platform UI, in logical pixels.
    ///
    /// On web this tracks the on-screen keyboard through `visualViewport`
    /// (see `crate::web::viewport` on `wasm32`); on Android this queries
    /// `DecorView.getRootWindowInsets()` for `systemBars() | displayCutout() |
    /// ime()` (falling back to `NativeActivity`'s `content_rect()` before the
    /// root view attaches); runners use it to keep content clear of
    /// status/gesture bars and scroll focused fields out of keyboard occlusion.
    /// Zero on desktop targets — nothing overlays the window there.
    pub fn safe_area_insets(&self) -> crate::api::SafeAreaInsets {
        self.window_driver.safe_area_insets(self.scale_factor)
    }

    /// Returns the window's content origin in screen coordinates plus size and scale.
    ///
    /// Returns `(content_x, content_y, width, height, scale_factor)` where the
    /// position is the top-left of the content area (below the title bar) in
    /// physical screen coordinates. Returns `None` if no window/backend is set
    /// or the host does not report screen positioning.
    pub fn window_content_origin(&self) -> Option<(i32, i32, u32, u32, f64)> {
        self.window_driver.content_origin()
    }

    /// Asks the next presented frame to leave a CPU copy of itself.
    ///
    /// The copy is taken from the swapchain texture inside
    /// [`Frame::present`], so it shows exactly what reached the screen and
    /// needs no knowledge of where the window is — the reason this exists:
    /// Wayland never exposes window positions, so no external screenshot
    /// tool can crop to the window. Collect the result with
    /// [`take_screenshot`](Self::take_screenshot); a redraw is requested so
    /// an idle app produces the frame promptly.
    pub fn request_screenshot(&mut self) {
        self.screenshot_pending = true;
        self.window_driver.request_redraw();
    }

    /// Returns the screenshot produced since the last call, if any.
    ///
    /// `Some(Err(..))` means a request was made but the frame could not be
    /// read back — the surface has no `COPY_SRC` usage, its format is one
    /// readback does not understand, or the GPU copy failed. HDR surfaces
    /// are read back clamped to SDR; see [`Screenshot`].
    pub fn take_screenshot(&mut self) -> Option<Result<Screenshot, ScreenshotError>> {
        if let Some(result) = self.screenshot_result.take() {
            return Some(result);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(result) = self.screenshot_async_result.borrow_mut().take() {
            return Some(result);
        }
        None
    }

    /// How readback must decode this swapchain's pixels.
    fn surface_encoding(
        &self,
    ) -> Result<crate::backend::screenshot::SurfaceEncoding, ScreenshotError> {
        #[cfg(feature = "hdr")]
        let sdr_white_nits = self.display.sdr_white_nits;
        #[cfg(not(feature = "hdr"))]
        let sdr_white_nits = crate::math::hdr_transfer::SDR_REFERENCE_WHITE_NITS;
        crate::backend::screenshot::SurfaceEncoding::of(
            self.surface_config.format,
            self.surface_config.color_space,
            sdr_white_nits,
        )
    }

    /// Whether [`request_screenshot`](Self::request_screenshot) can succeed
    /// on this surface.
    pub fn screenshot_supported(&self) -> bool {
        !matches!(self.surface, RenderSurface::Detached)
            && self
                .surface_config
                .usage
                .contains(wgpu::TextureUsages::COPY_SRC)
            && self.surface_encoding().is_ok()
    }

    /// Records the swapchain copy for a pending screenshot into `encoder`.
    ///
    /// Must be recorded after every draw into the surface and before the
    /// encoder is submitted; the buffer is read in
    /// [`finish_screenshot`](Self::finish_screenshot) once that submission
    /// has executed.
    fn begin_screenshot(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        surface_texture: &wgpu::Texture,
    ) -> Result<TextureReadback, ScreenshotError> {
        if !self
            .surface_config
            .usage
            .contains(wgpu::TextureUsages::COPY_SRC)
        {
            return Err(ScreenshotError::Unsupported(
                "surface was created without COPY_SRC usage".into(),
            ));
        }
        let encoding = self.surface_encoding()?;
        let readback = TextureReadback::with_bytes_per_pixel(
            &self.device,
            self.surface_config.width,
            self.surface_config.height,
            encoding.bytes_per_pixel(),
        )
        .map_err(crate::backend::ReadbackError::from)?;
        readback.copy_texture_to_buffer(encoder, surface_texture);
        Ok(readback)
    }

    /// Waits for the copy recorded by `begin_screenshot` and converts it to
    /// straight RGBA8. Blocks on the GPU — acceptable for a diagnostic
    /// capture, never on a hot path.
    #[cfg(not(target_arch = "wasm32"))]
    fn finish_screenshot(&self, readback: TextureReadback) -> Result<Screenshot, ScreenshotError> {
        let encoding = self.surface_encoding()?;
        let alpha_mode = self.surface_config.alpha_mode;
        let blend_space = crate::backend::BlendSpace::of_format(self.render_format);
        let pixels = readback.read_pixels_blocking(&self.device)?;
        let (width, height) = readback.dimensions();
        Ok(Screenshot {
            width,
            height,
            rgba: crate::backend::screenshot::to_rgba8(&pixels, encoding, alpha_mode, blend_space),
        })
    }

    /// Finishes the swapchain readback asynchronously on `wasm32`, storing the
    /// decoded [`Screenshot`] into `screenshot_async_result` and requesting a
    /// redraw so an idle app delivers it on the next frame.
    #[cfg(target_arch = "wasm32")]
    fn spawn_finish_screenshot(&self, readback: TextureReadback) {
        let encoding = match self.surface_encoding() {
            Ok(enc) => enc,
            Err(err) => {
                *self.screenshot_async_result.borrow_mut() = Some(Err(err));
                return;
            }
        };
        let alpha_mode = self.surface_config.alpha_mode;
        let blend_space = crate::backend::BlendSpace::of_format(self.render_format);
        let (width, height) = readback.dimensions();
        let slot = std::rc::Rc::clone(&self.screenshot_async_result);
        let window = self.window_driver.winit_window().cloned();
        let waker = self.window_driver.redraw_waker();
        wasm_bindgen_futures::spawn_local(async move {
            let result = readback
                .read_pixels_async()
                .await
                .map_err(ScreenshotError::from)
                .map(|pixels| Screenshot {
                    width,
                    height,
                    rgba: crate::backend::screenshot::to_rgba8(
                        &pixels,
                        encoding,
                        alpha_mode,
                        blend_space,
                    ),
                });
            *slot.borrow_mut() = Some(result);
            if let Some(w) = window {
                w.request_redraw();
            } else if let Some(waker) = waker {
                waker();
            }
        });
    }

    /// Requests a new window content size in logical pixels.
    ///
    /// This is a request to the windowing system or host, not a guarantee: the
    /// window manager or plugin host may clamp the size (minimum size, display
    /// bounds) or apply it asynchronously. When the size actually changes, the
    /// resulting resize event flows through the app's normal resize path. Query
    /// [`window_content_origin`](Self::window_content_origin) afterwards for
    /// the size that actually took effect.
    ///
    /// Returns `false` if no window/backend is set, the host does not support
    /// resize requests, or the requested size is not finite and positive.
    pub fn request_inner_size(&self, width: f32, height: f32) -> bool {
        self.window_driver.request_inner_size(width, height)
    }

    /// Reports whether the attached window is currently inside an interactive
    /// OS live-resize drag.
    ///
    /// On macOS this queries AppKit's `NSView.inLiveResize` /
    /// `NSWindow.inLiveResize`. Returns `false` on other platforms, offscreen
    /// renderers, or when no window is attached.
    #[inline]
    pub fn is_in_live_resize(&self) -> bool {
        self.has_surface() && self.window_driver.is_in_live_resize()
    }

    /// Enables or disables transactional surface presentation.
    ///
    /// On macOS Metal surfaces this toggles `CAMetalLayer.presentsWithTransaction`,
    /// which `wgpu-hal` 31 reads on every drawable acquire: when enabled,
    /// presentation commits the command buffer, waits until it is scheduled
    /// (`waitUntilScheduled`), and presents the drawable inside the active
    /// CoreAnimation transaction so the window frame and rendered content
    /// resize on the same display refresh.
    ///
    /// # Performance
    ///
    /// Waiting until scheduled de-pipelines CPU/GPU submission and reduces
    /// steady-state throughput. Enable this only while an interactive live
    /// resize is in progress (see [`sync_live_resize`](Self::sync_live_resize))
    /// and restore normal pipelined presentation (`false`) as soon as the drag
    /// ends.
    ///
    /// Returns `true` if transactional presentation is active after this call;
    /// always returns `false` on non-macOS targets, offscreen renderers, or
    /// detached surfaces.
    pub fn set_transactional_present(&mut self, enabled: bool) -> bool {
        if !self.has_surface() {
            self.transactional_present = false;
            return false;
        }
        if enabled == self.transactional_present {
            return self.transactional_present;
        }
        let applied = self.window_driver.set_transactional_present(enabled);
        let active = enabled && applied;
        tracing::debug!(enabled, applied, active, "Transactional present updated");
        self.transactional_present = active;
        self.transactional_present
    }

    /// Returns `true` if transactional presentation is currently active on
    /// this renderer's surface.
    #[inline]
    pub fn is_transactional_present(&self) -> bool {
        self.transactional_present
    }

    /// Applies native macOS window chrome (unified transparent titlebar,
    /// custom traffic-light inset, behind-window `NSVisualEffectView` vibrancy,
    /// and floating utility-window styling) to the attached window.
    ///
    /// The configuration is stored on the renderer so attaching or resuming a
    /// window via [`set_window`](Self::set_window) re-applies it automatically
    /// and [`handle_window_event`](Self::handle_window_event) refreshes custom
    /// traffic-light insets on `Resized` and `ScaleFactorChanged` events.
    ///
    /// Returns `true` if applied to a live macOS window; returns `false` on
    /// non-macOS targets, offscreen renderers, or before a window is attached.
    pub fn apply_macos_chrome(&mut self, chrome: crate::api::MacosWindowChrome) -> bool {
        self.macos_chrome = Some(chrome);
        let Some(stored) = self.macos_chrome.as_ref() else {
            return false;
        };
        self.window_driver.apply_macos_chrome(stored)
    }

    /// Returns the most recent [`MacosWindowChrome`](crate::api::MacosWindowChrome)
    /// configured via [`apply_macos_chrome`](Self::apply_macos_chrome), if any.
    #[inline]
    pub fn macos_chrome(&self) -> Option<&crate::api::MacosWindowChrome> {
        self.macos_chrome.as_ref()
    }

    /// Starts an outbound OS drag-and-drop session carrying `payload` from the
    /// attached window.
    ///
    /// On macOS invokes AppKit's `beginDraggingSessionWithItems:event:source:`
    /// without disturbing `winit`'s view hierarchy or event handling. Returns
    /// `true` when the OS dragging session began; returns `false` on
    /// unsupported targets, offscreen renderers, or empty payloads.
    pub fn begin_outbound_drag(&self, payload: &crate::api::OutboundDragPayload) -> bool {
        if payload.items.is_empty() {
            return false;
        }
        self.window_driver.begin_outbound_drag(payload)
    }

    /// Synchronizes transactional presentation with the window's live-resize
    /// state and returns whether a live resize is active.
    ///
    /// Enables transactional presentation when [`is_in_live_resize`](Self::is_in_live_resize)
    /// is `true` and disables it as soon as the drag ends. Built-in runners
    /// ([`AppLoop`](crate::app_loop::AppLoop) and `lumina-ui`) call this
    /// automatically on `Resized`, `RedrawRequested`, and `about_to_wait`;
    /// custom winit loops can call it in the same places.
    pub fn sync_live_resize(&mut self) -> bool {
        let live = self.is_in_live_resize();
        self.set_transactional_present(live);
        live
    }

    /// Resizes the rendering surface to a window of `width` × `height`
    /// physical pixels.
    ///
    /// A window longer than the device's largest texture renders at the
    /// largest size of its shape that fits, and the surface presents that
    /// frame scaled to the window: a lower resolution of the same picture,
    /// reported as [`Degraded::Resolution`](crate::compositor::Degraded::Resolution)
    /// in every frame's [fidelity report](Self::last_fidelity_report).
    ///
    /// It reconfigures even at the current size, and the window setup relies
    /// on that: once the window is visible it reconfigures at the same size,
    /// since macOS may not apply a configure made while it was hidden. A
    /// second resize per event is a caller handling the event twice, not
    /// something to skip here.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.pending_resize = None;
        if width > 0 && height > 0 {
            let fit = allocate::fit_frame(width, height, allocate::max_texture_side(&self.device));
            tracing::info!(width, height, render_fit = fit.factor, "Renderer resized");
            self.window_size = (width, height);
            self.render_fit = fit.factor;
            self.surface_config.width = fit.width;
            self.surface_config.height = fit.height;
            if let RenderSurface::Window { surface, .. } = &self.surface {
                surface.configure(&self.device, &self.surface_config);
            }
            self.compositor
                .set_scale_factor(self.scale_factor * self.render_fit);
            self.resize_refusal = self.resize_targets(fit.width, fit.height).err();
        }
    }

    /// The compositor's targets, any offscreen surface, and the HDR
    /// intermediate, at a frame size fitted to the device.
    fn resize_targets(&mut self, width: u32, height: u32) -> Result<(), OverDeviceLimit> {
        self.compositor.resize(&self.device, width, height)?;
        if let RenderSurface::Offscreen { target } = &mut self.surface {
            *target = crate::backend::render_targets::RenderTarget::new(
                &self.device,
                width,
                height,
                self.surface_config.format,
                Some("Lumina Offscreen Surface"),
            )?;
        }
        #[cfg(feature = "hdr")]
        {
            self.hdr_intermediate = crate::backend::render_targets::RenderTarget::new(
                &self.device,
                width,
                height,
                wgpu::TextureFormat::Rgba16Float,
                Some("Lumina HDR Intermediate"),
            )?;
        }
        #[cfg(not(feature = "hdr"))]
        if let Some(wg) = &mut self.wide_gamut {
            wg.intermediate = crate::backend::render_targets::RenderTarget::new(
                &self.device,
                width,
                height,
                wgpu::TextureFormat::Rgba16Float,
                Some("Lumina Wide-Gamut Intermediate"),
            )?;
        }
        Ok(())
    }

    /// Sets the HDR rendering configuration.
    ///
    /// Controls exposure, tone mapping operator, and display peak luminance.
    /// Takes effect on the next frame.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::{HdrConfig, ToneMapOperator};
    ///
    /// renderer.set_hdr_config(HdrConfig {
    ///     operator: ToneMapOperator::AcesFilmic,
    ///     exposure_ev: 0.5,
    ///     max_nits: 80.0,
    /// });
    /// ```
    #[cfg(feature = "hdr")]
    pub fn set_hdr_config(&mut self, config: crate::api::HdrConfig) {
        tracing::debug!(
            operator = ?config.operator,
            exposure_ev = config.exposure_ev,
            max_nits = config.max_nits,
            "HDR config updated"
        );
        self.hdr_resolve.set_config(config);
    }

    /// Returns the current HDR rendering configuration.
    #[cfg(feature = "hdr")]
    #[inline]
    pub fn hdr_config(&self) -> &crate::api::HdrConfig {
        self.hdr_resolve.config()
    }

    /// Turns on bloom — the glow bright HDR content spills onto its
    /// surroundings — or retunes it. Takes effect on the next frame.
    ///
    /// Bloom extracts everything brighter than
    /// [`BloomConfig::threshold`](crate::BloomConfig::threshold) (after
    /// exposure), blurs it, and adds it back before tone mapping. Off by
    /// default and free when off.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::BloomConfig;
    ///
    /// renderer.set_bloom_config(BloomConfig {
    ///     intensity: 0.3,
    ///     ..Default::default()
    /// });
    /// ```
    #[cfg(feature = "hdr")]
    pub fn set_bloom_config(&mut self, config: crate::api::BloomConfig) {
        tracing::debug!(
            threshold = config.threshold,
            knee = config.knee,
            intensity = config.intensity,
            max_mip_levels = config.max_mip_levels,
            "Bloom config updated"
        );
        self.hdr_resolve.set_bloom_config(config);
    }

    /// Turns bloom off and releases its GPU textures.
    #[cfg(feature = "hdr")]
    pub fn clear_bloom_config(&mut self) {
        self.hdr_resolve.clear_bloom_config();
    }

    /// Returns the bloom configuration, or `None` when bloom is off.
    #[cfg(feature = "hdr")]
    #[inline]
    pub fn bloom_config(&self) -> Option<&crate::api::BloomConfig> {
        self.hdr_resolve.bloom_config()
    }

    /// Returns true if the current surface supports HDR output.
    ///
    /// When true, the swapchain is presented in an HDR color space
    /// (`Rgba16Float` as scRGB, or `Rgb10a2Unorm` as HDR10) and values > 1.0
    /// reach the display brighter than SDR white.
    ///
    /// When false, the swapchain is standard sRGB and all values are
    /// clamped to `[0, 1]`.
    #[cfg(feature = "hdr")]
    #[inline]
    pub fn supports_hdr(&self) -> bool {
        self.display.is_hdr()
    }

    /// The display the tonemap pass encodes for: the surface's encoding and
    /// the luminance the OS shows a value of 1.0 at.
    #[cfg(feature = "hdr")]
    #[inline]
    pub fn display_target(&self) -> crate::api::DisplayTarget {
        self.display
    }

    /// Returns the active output color gamut of the swapchain.
    ///
    /// Returns [`ColorGamut::DisplayP3`](crate::ColorGamut::DisplayP3) when
    /// a Display P3, P3-clamped scRGB, or HDR wide-gamut swapchain is active,
    /// and [`ColorGamut::Srgb`](crate::ColorGamut::Srgb) otherwise (including
    /// when `ColorGamut::DisplayP3` was requested on an sRGB-only surface).
    #[inline]
    pub fn active_color_gamut(&self) -> crate::api::ColorGamut {
        self.active_color_gamut
    }

    /// Returns the configured swapchain [`wgpu::SurfaceColorSpace`].
    #[inline]
    pub fn surface_color_space(&self) -> wgpu::SurfaceColorSpace {
        self.surface_config.color_space
    }

    /// Returns the active surface format.
    ///
    /// This is the format of the swapchain texture. Common values:
    /// - `Bgra8UnormSrgb` / `Bgra8Unorm` — standard SDR or 8-bit Display P3
    /// - `Rgb10a2Unorm` — 10-bit Display P3 SDR or HDR10 (PQ-encoded)
    /// - `Rgba16Float` — scRGB wide-gamut SDR (DX12) or HDR (macOS EDR, Windows scRGB)
    #[inline]
    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.surface_config.format
    }

    /// Returns the display's peak luminance in nits.
    ///
    /// On an HDR surface this is what the OS reports for the display
    /// (Windows, macOS, and the web report it; Linux does not yet), falling
    /// back to a conservative 400.0 when it reports nothing. SDR surfaces
    /// report 80.0, the SDR reference white. Feed it to
    /// [`HdrConfig::max_nits`](crate::api::HdrConfig) for the Reinhard
    /// operator's white point.
    #[cfg(feature = "hdr")]
    pub fn peak_luminance_nits(&self) -> f32 {
        if !self.display.is_hdr() {
            return crate::math::hdr_transfer::SDR_REFERENCE_WHITE_NITS;
        }
        match &self.surface {
            RenderSurface::Window { surface, .. } => surface
                .display_hdr_info(&self.adapter)
                .luminance
                .and_then(|luminance| luminance.max_nits)
                .filter(|nits| nits.is_finite() && *nits > 0.0)
                .unwrap_or(400.0),
            RenderSurface::Offscreen { .. } => crate::math::hdr_transfer::SDR_REFERENCE_WHITE_NITS,
            RenderSurface::Detached => 400.0,
        }
    }

    /// Returns the current logical size (in logical pixels).
    ///
    /// This is what you should use for layout calculations. Lumina handles
    /// HiDPI scaling automatically.
    #[inline]
    pub fn size(&self) -> (f32, f32) {
        if let Some((w, h)) = self.pending_resize {
            let scale = self.scale_factor.max(f32::EPSILON);
            return (w as f32 / scale, h as f32 / scale);
        }
        self.compositor.logical_size()
    }

    /// Returns the window's size in physical pixels, the unit its events'
    /// positions arrive in.
    ///
    /// Most users should use [`size()`](Self::size) instead, which returns
    /// logical pixels for layout. A window longer than the device's largest
    /// texture renders smaller than this (see [`resize`](Self::resize)).
    #[inline]
    pub fn physical_size(&self) -> (u32, u32) {
        self.window_size
    }

    /// Returns the last surface size that was successfully rendered to.
    /// Returns a reference to the GPU device.
    #[inline]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Returns a clone of the device Arc.
    ///
    /// Useful when you need to hold a device reference while also borrowing
    /// other parts of the renderer mutably (e.g., textures).
    #[inline]
    pub fn device_arc(&self) -> std::sync::Arc<wgpu::Device> {
        self.device.clone()
    }

    /// Returns a reference to the command queue.
    #[inline]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Returns a clone of the queue Arc.
    ///
    /// Useful when you need to hold a queue reference while also borrowing
    /// other parts of the renderer mutably (e.g., compositor).
    #[inline]
    pub fn queue_arc(&self) -> std::sync::Arc<wgpu::Queue> {
        self.queue.clone()
    }

    // === Foreign Textures ===

    /// Returns the format the renderer draws into: `Bgra8UnormSrgb` for SDR
    /// rendering and `Rgba16Float` for HDR.
    #[inline]
    pub fn render_target_format(&self) -> wgpu::TextureFormat {
        self.render_format
    }

    /// Registers a view of a texture another renderer draws into, to show
    /// with [`View::foreign_texture`](crate::View::foreign_texture) or
    /// [`Quad::foreign_texture`](crate::Quad::foreign_texture).
    ///
    /// The texture must be created on this renderer's device, single-sampled
    /// 2D, with `TextureUsages::TEXTURE_BINDING`, in `Rgba8UnormSrgb`,
    /// `Bgra8UnormSrgb` or `Rgba16Float` — any of them, whatever
    /// [`render_target_format`](Self::render_target_format) is. Render into
    /// it before each frame, from [`on_pre_render`](Self::on_pre_render) or a
    /// submission of your own.
    ///
    /// # Errors
    ///
    /// The [`ForeignTextureError`] naming the requirement the texture misses.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let texture = renderer.device().create_texture(&wgpu::TextureDescriptor {
    ///     size: wgpu::Extent3d { width: 1280, height: 720, depth_or_array_layers: 1 },
    ///     format: wgpu::TextureFormat::Rgba8UnormSrgb,
    ///     usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    ///     // ...
    /// });
    /// let id = renderer.register_foreign_texture(Arc::new(texture.create_view(&Default::default())))?;
    /// ```
    pub fn register_foreign_texture(
        &mut self,
        view: Arc<wgpu::TextureView>,
    ) -> Result<ForeignTextureId, ForeignTextureError> {
        let layout = self
            .compositor
            .texture_bind_group_layout()
            .ok_or(ForeignTextureError::CompositorNotInitialized)?;
        self.textures.register_foreign(&self.device, layout, view)
    }

    /// Replaces a foreign texture's view after its producer recreated the
    /// texture (a resize, say). Views showing `id` draw the new one from the
    /// next frame.
    ///
    /// # Errors
    ///
    /// [`ForeignTextureError::NotFound`] for an unregistered id, or the error
    /// naming the requirement the new texture misses.
    pub fn update_foreign_texture(
        &mut self,
        id: ForeignTextureId,
        view: Arc<wgpu::TextureView>,
    ) -> Result<(), ForeignTextureError> {
        let layout = self
            .compositor
            .texture_bind_group_layout()
            .ok_or(ForeignTextureError::CompositorNotInitialized)?;
        self.textures.update_foreign(&self.device, layout, id, view)
    }

    /// Forgets a foreign texture. Stop showing it first: a view still naming
    /// it samples the pipeline's 1×1 white fallback texture.
    ///
    /// # Errors
    ///
    /// [`ForeignTextureError::NotFound`] for an unregistered id.
    pub fn unregister_foreign_texture(
        &mut self,
        id: ForeignTextureId,
    ) -> Result<(), ForeignTextureError> {
        self.textures.unregister_foreign(id)
    }

    /// Registers a callback invoked before each frame render.
    ///
    /// Foreign renderers should encode their GPU commands here. The callback
    /// can optionally return a `CommandBuffer` that Lumina includes in the
    /// same `queue.submit()` batch, guaranteeing execution order.
    ///
    /// # Example
    ///
    /// ```ignore
    /// renderer.on_pre_render(move |device, queue| {
    ///     let mut encoder = device.create_command_encoder(&Default::default());
    ///     // Render foreign content to shared texture...
    ///     Some(encoder.finish())
    /// });
    /// ```
    pub fn on_pre_render<F>(&mut self, callback: F)
    where
        F: FnMut(&wgpu::Device, &wgpu::Queue) -> Option<wgpu::CommandBuffer> + 'static,
    {
        self.pre_render_callbacks.push(Box::new(callback));
    }

    /// Sets the developer-tool overlay drawn above the next frame's content.
    ///
    /// For tooling that lives *outside* the app and so cannot reach the frame
    /// chain: [`AppLoop`](crate::app_loop::AppLoop) uses it to draw the F12
    /// inspector over an app that owns its own `frame(..)…present()`. The
    /// overlay is consumed by the next [`Frame::present`] and applies to that
    /// frame only, so a tool pushes it every frame it should be visible.
    /// Inside a frame chain, prefer [`Frame::add_render_data`].
    ///
    /// The quads and text carry their own
    /// [`RenderLayer`](crate::RenderLayer), so overlay-layer content
    /// composites above the app's on either render path, regardless of z.
    #[cfg(feature = "devtools")]
    pub fn set_devtools_overlay(
        &mut self,
        quads: Vec<Quad>,
        text: Vec<crate::layout::PositionedText>,
    ) {
        // The signature does not change with the `text` feature — a tool
        // builds the same overlay either way — but without a text engine
        // there is nothing to render the labels with.
        #[cfg(not(feature = "text"))]
        drop(text);
        self.devtools_overlay = Some(DevtoolsOverlay {
            quads,
            #[cfg(feature = "text")]
            text,
        });
    }

    /// Starts profiling wall-clock timing for the upcoming frame.
    ///
    /// Call at the top of an outer frame loop (before rebuild, tick, and
    /// layout) so [`FrameProfile::wall_time_us`](crate::FrameProfile::wall_time_us)
    /// and budget calculations include application phases alongside rendering.
    /// [`Frame::present`] sees the active frame and skips restarting the clock.
    #[cfg(feature = "profiler")]
    pub fn begin_profiler_frame(&mut self) {
        let frame_number = self.compositor.frame_number;
        self.compositor.profiler.begin_frame(frame_number);
    }

    /// Queues the built-in profiler overlay (frame-time bar chart and text
    /// readout) to draw above the next frame's content.
    ///
    /// Consumed by the next [`Frame::present`], so callers push it each frame
    /// the overlay should stay visible. Avoids overlapping borrows between
    /// `compositor.profiler()` and `renderer.text()`.
    #[cfg(feature = "profiler")]
    pub fn push_profiler_overlay(&mut self, origin: [f32; 2], target_fps: f32, z_index: f32) {
        use crate::compositor::profiler::overlay;
        let profiler = self.compositor.profiler();
        let quads = overlay::render_quads(profiler, origin, target_fps, z_index);
        #[cfg(feature = "text")]
        let lines = overlay::text_lines(profiler);
        #[cfg(feature = "text")]
        let text_layout = overlay::text_layout(origin, z_index);
        self.profiler_overlay = Some(ProfilerOverlay {
            quads,
            #[cfg(feature = "text")]
            lines,
            #[cfg(feature = "text")]
            text_layout,
        });
    }

    /// Returns the current surface configuration.
    #[inline]
    pub fn surface_config(&self) -> &wgpu::SurfaceConfiguration {
        &self.surface_config
    }

    /// Returns the active swapchain [`wgpu::CompositeAlphaMode`].
    #[inline]
    pub fn surface_alpha_mode(&self) -> wgpu::CompositeAlphaMode {
        self.surface_config.alpha_mode
    }

    /// Returns the current presentation mode.
    #[inline]
    pub fn presentation_mode(&self) -> PresentationMode {
        self.presentation_mode
    }

    /// Returns the actual wgpu present mode being used.
    ///
    /// This may differ from the requested mode if it wasn't available.
    #[inline]
    pub fn actual_present_mode(&self) -> wgpu::PresentMode {
        self.surface_config.present_mode
    }

    /// Returns `true` when this renderer draws to an offscreen texture rather
    /// than a window swapchain (created via [`Renderer::new_headless`]).
    #[inline]
    pub fn is_headless(&self) -> bool {
        matches!(self.surface, RenderSurface::Offscreen { .. })
    }

    /// Returns `true` when this renderer currently holds a live window
    /// presentation surface.
    ///
    /// Returns `false` after [`release_surface`](Self::release_surface) (until
    /// [`resume_surface`](Self::resume_surface) or
    /// [`resume_window`](Self::resume_window) attaches a new one) and for
    /// offscreen renderers.
    #[inline]
    pub fn has_surface(&self) -> bool {
        matches!(self.surface, RenderSurface::Window { .. })
    }

    /// Detaches the presentation surface while keeping the GPU device, queue,
    /// compositor pipelines, glyph atlas, and texture caches alive.
    ///
    /// Call this from winit's `ApplicationHandler::suspended` (required on
    /// Android, where the OS destroys the native window on backgrounding) or
    /// before recreating a lost swapchain. While detached, [`frame`](Self::frame)
    /// returns [`RenderError::SurfaceDetached`], [`resize`](Self::resize) records
    /// the new dimensions for the next attach without touching a swapchain, and
    /// [`has_surface`](Self::has_surface) returns `false`.
    ///
    /// Also releases any attached [`Window`](winit::window::Window) handle,
    /// accessibility bridge, and window-bound wake hooks so the OS window can
    /// drop cleanly. Re-attach with [`resume_surface`](Self::resume_surface) or
    /// [`resume_window`](Self::resume_window).
    ///
    /// Idempotent when already detached, and a no-op on offscreen/headless
    /// renderers.
    pub fn release_surface(&mut self) {
        if !matches!(self.surface, RenderSurface::Window { .. }) {
            return;
        }
        tracing::info!("Renderer releasing surface");
        self.surface = RenderSurface::Detached;
        self.transactional_present = false;
        self.window_driver.release();
        self.textures.clear_redraw_waker();
        if let Some(source) = self.preference_source.as_mut() {
            source.unwatch();
        }
        self.screenshot_pending = false;
        #[cfg(target_arch = "wasm32")]
        {
            self.screenshot_async_result.borrow_mut().take();
        }
    }

    /// Attaches a new presentation surface on the existing GPU device without
    /// rebuilding compositor pipelines, glyph atlases, or texture caches.
    ///
    /// Call this after [`release_surface`](Self::release_surface) (e.g. on
    /// `ApplicationHandler::resumed`) or directly to recover from
    /// [`SurfaceFailure::Lost`]. If a window surface is currently attached, it
    /// is released first so backends that reject two surfaces on the same
    /// native window (Vulkan, Metal) succeed cleanly.
    ///
    /// When `width` or `height` is zero, the previous non-zero window
    /// dimension is reused (clamped to at least 1 px). When using a winit
    /// window, prefer [`resume_window`](Self::resume_window) or follow this
    /// call with [`set_scale_factor`](Self::set_scale_factor) and
    /// [`set_window`](Self::set_window).
    ///
    /// # Errors
    /// - [`RenderError::OffscreenSurface`] if called on a headless renderer.
    /// - [`RenderError::CreateSurface`] if creating the wgpu surface fails.
    /// - [`RenderError::IncompatibleSurfaceFormat`] if the new surface does not
    ///   support the format the compositor's pipelines were compiled for.
    pub fn resume_surface(
        &mut self,
        window: impl Into<wgpu::SurfaceTarget<'window>>,
        width: u32,
        height: u32,
    ) -> Result<(), RenderError> {
        if matches!(self.surface, RenderSurface::Offscreen { .. }) {
            return Err(RenderError::OffscreenSurface);
        }
        // Drop any existing swapchain before creating a replacement: Vulkan
        // and Metal reject a second surface on the same native window.
        if matches!(self.surface, RenderSurface::Window { .. }) {
            self.release_surface();
        }

        let surface = self.instance.create_surface(window)?;
        let surface_caps = surface.get_capabilities(&self.adapter);
        if surface_caps.formats.is_empty() || surface_caps.alpha_modes.is_empty() {
            return Err(RenderError::IncompatibleSurfaceFormat {
                expected: self.render_format,
            });
        }

        #[cfg(feature = "hdr")]
        let (surface_format, view_formats, color_space) = {
            let negotiation = crate::backend::render_targets::negotiate_hdr_surface_with_options(
                &surface_caps,
                self.requested_color_gamut,
                self.transparent,
            );
            let new_display = display_target(&surface, &self.adapter, negotiation.encoding);
            let surface_format = negotiation.surface_format;
            let new_render_format = negotiation.render_format;
            let view_formats = if new_render_format != surface_format {
                vec![new_render_format]
            } else {
                vec![]
            };
            if new_render_format != self.render_format || new_display != self.display {
                self.hdr_resolve
                    .retarget(&self.device, new_render_format, new_display);
                self.render_format = new_render_format;
                self.display = new_display;
            }
            self.active_color_gamut = if negotiation.encoding.is_wide_gamut() {
                crate::api::ColorGamut::DisplayP3
            } else {
                crate::api::ColorGamut::Srgb
            };
            (surface_format, view_formats, negotiation.color_space)
        };

        #[cfg(not(feature = "hdr"))]
        let (surface_format, view_formats, color_space) = if let Some(wg) = &mut self.wide_gamut {
            // Compositor pipelines are compiled for Rgba16Float, so any resumed
            // surface format works by retargeting `GamutResolvePipeline`.
            let negotiation = crate::backend::render_targets::negotiate_sdr_surface(
                &surface_caps,
                self.requested_color_gamut,
                crate::backend::BlendSpace::Linear,
                self.transparent,
            );
            let surface_format = negotiation.surface_format;
            let new_render_format = negotiation.render_format;
            let view_formats = if new_render_format != surface_format {
                vec![new_render_format]
            } else {
                vec![]
            };
            if new_render_format != self.render_format {
                wg.resolve = crate::backend::pipelines::GamutResolvePipeline::new(
                    &self.device,
                    new_render_format,
                );
                self.render_format = new_render_format;
            }
            wg.encoding = negotiation
                .resolve_encoding
                .unwrap_or(crate::backend::pipelines::GamutOutputEncoding::SrgbLinear);
            self.active_color_gamut = negotiation.color_gamut;
            (surface_format, view_formats, negotiation.color_space)
        } else {
            let (surface_format, view_formats) =
                select_compatible_surface_format(&surface_caps.formats, self.render_format)?;
            self.active_color_gamut = crate::api::ColorGamut::Srgb;
            (surface_format, view_formats, wgpu::SurfaceColorSpace::Auto)
        };

        let width = if width > 0 {
            width
        } else {
            self.window_size.0.max(1)
        };
        let height = if height > 0 {
            height
        } else {
            self.window_size.1.max(1)
        };
        let fit = allocate::fit_frame(width, height, allocate::max_texture_side(&self.device));
        let actual_present_mode = self.presentation_mode.select_best(&surface_caps);
        let surface_usage =
            super::select_surface_usage(self.adapter.get_info().backend, surface_caps.usages);

        let alpha_mode = config::select_alpha_mode(&surface_caps.alpha_modes, self.transparent);
        let surface_config = wgpu::SurfaceConfiguration {
            usage: surface_usage,
            format: surface_format,
            width: fit.width,
            height: fit.height,
            present_mode: actual_present_mode,
            alpha_mode,
            view_formats,
            desired_maximum_frame_latency: super::MAX_FRAME_LATENCY,
            color_space,
        };
        surface.configure(&self.device, &surface_config);
        self.compositor.set_surface_alpha_mode(alpha_mode);
        #[cfg(feature = "hdr")]
        self.hdr_resolve.set_alpha_mode(alpha_mode);

        let targets_changed = fit.width != self.surface_config.width
            || fit.height != self.surface_config.height
            || self.resize_refusal.is_some();
        self.window_size = (width, height);
        self.render_fit = fit.factor;
        self.surface_config = surface_config;
        self.surface = RenderSurface::Window {
            surface,
            caps: surface_caps,
        };
        self.compositor
            .set_scale_factor(self.scale_factor * self.render_fit);
        if targets_changed {
            self.resize_refusal = self.resize_targets(fit.width, fit.height).err();
        } else {
            self.compositor.request_full_redraw();
        }
        tracing::info!(
            width,
            height,
            render_fit = fit.factor,
            format = ?surface_format,
            "Renderer resumed surface"
        );
        Ok(())
    }

    /// Sets the presentation mode.
    ///
    /// Use `PresentationMode::Mailbox` for high-refresh displays to achieve
    /// the lowest latency without tearing. Falls back to the best available
    /// mode if the requested mode isn't supported. No-op for offscreen
    /// renderers.
    pub fn set_presentation_mode(&mut self, mode: PresentationMode) {
        self.presentation_mode = mode;
        if let RenderSurface::Window { surface, caps } = &self.surface {
            self.surface_config.present_mode = mode.select_best(caps);
            surface.configure(&self.device, &self.surface_config);
        }
    }

    /// Returns the available presentation modes for this surface.
    pub fn available_present_modes(&self) -> &[wgpu::PresentMode] {
        match &self.surface {
            RenderSurface::Window { caps, .. } => &caps.present_modes,
            RenderSurface::Offscreen { .. } | RenderSurface::Detached => &[],
        }
    }

    /// Returns true if the specified presentation mode is available.
    pub fn is_present_mode_available(&self, mode: PresentationMode) -> bool {
        match &self.surface {
            RenderSurface::Window { caps, .. } => caps.present_modes.contains(&mode.to_wgpu()),
            RenderSurface::Offscreen { .. } | RenderSurface::Detached => false,
        }
    }

    /// Returns a reference to the GPU adapter.
    #[inline]
    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    /// Returns the window's HiDPI scale factor: physical window pixels per
    /// logical pixel.
    #[inline]
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// The user's display preferences as this renderer acts on them: the
    /// system's, read when the renderer is created and kept current while
    /// the app runs, with
    /// [`set_preference_overrides`](Self::set_preference_overrides) applied
    /// over them. Every tree the renderer lays out takes their motion
    /// preference, and every backdrop it draws follows their transparency
    /// preference.
    #[inline]
    pub fn preferences(&self) -> crate::SystemPreferences {
        self.preferences.effective()
    }

    /// Sets preferences that replace the system's, axis by axis: an in-app
    /// accessibility setting, a test. An axis left `None` follows the system
    /// again. Takes effect from the next frame.
    pub fn set_preference_overrides(&mut self, overrides: crate::PreferenceOverrides) {
        if self.preferences.set_overrides(overrides) {
            self.apply_preferences();
        }
    }

    /// The overrides [`set_preference_overrides`](Self::set_preference_overrides) set.
    #[inline]
    pub fn preference_overrides(&self) -> crate::PreferenceOverrides {
        self.preferences.overrides()
    }

    /// The system's preferences as last read, under any override: what
    /// [`preferences`](Self::preferences) goes back to on an axis whose
    /// override is dropped. An appearance setting reads it to say what
    /// "follow the system" currently means, or to drop an override that
    /// asks for what the system already prefers.
    #[inline]
    pub fn system_preferences(&self) -> crate::SystemPreferences {
        self.preferences.system()
    }

    /// The colour scheme of [`preferences`](Self::preferences).
    #[inline]
    pub fn color_scheme(&self) -> crate::ColorScheme {
        self.preferences().color_scheme
    }

    /// Takes `reading` as the system's preferences and acts on them if the
    /// effective preferences changed.
    fn observe_preferences(&mut self, reading: crate::SystemPreferences) {
        if self.preferences.observe(reading) {
            self.apply_preferences();
        }
    }

    /// Hands the effective preferences to the parts of the engine that act
    /// on them outside a tree's layout.
    fn apply_preferences(&mut self) {
        let preferences = self.preferences();
        tracing::info!(?preferences, "display preferences changed");
        self.compositor.set_preferences(preferences);
    }

    /// Sets the HiDPI scale factor.
    ///
    /// All rendering coordinates are in logical pixels. The renderer
    /// automatically scales to physical pixels for crisp rendering.
    ///
    /// Call this when the window's scale factor changes.
    /// Consider using [`handle_window_event`](Self::handle_window_event) instead
    /// for automatic handling of resize and scale factor events.
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = scale;
        self.compositor.set_scale_factor(scale * self.render_fit);
    }

    /// Sets the design tokens of the app.
    ///
    /// A design language sets them once and every view follows them. Their
    /// [`motion`](crate::DesignTokens::motion) profile is the ambient motion:
    /// every hover, press, focus, selection and value spring uses it unless a
    /// view calls [`View::transition`](crate::View::transition) or a per-state
    /// variant. Applied at the next [`layout_view_tree`](Self::layout_view_tree):
    /// text tiers re-resolve against the new ramp and density, and views
    /// already animating are retuned in place. Defaults to
    /// [`DesignTokens::default`](crate::DesignTokens::default).
    pub fn set_design_tokens(&mut self, tokens: crate::DesignTokens) {
        self.design_tokens = tokens;
    }

    /// The design tokens views resolve against.
    #[must_use]
    pub fn design_tokens(&self) -> &crate::DesignTokens {
        &self.design_tokens
    }

    /// The transition interactive views animate with when they don't set their
    /// own: the tokens' motion profile.
    #[must_use]
    pub fn default_transition(&self) -> crate::Transition {
        self.design_tokens.motion.transition()
    }

    /// Handles the renderer's own part of a window event: the part that
    /// belongs to the window, whatever the app draws in it.
    ///
    /// - `Resized` resizes the surface
    /// - `ScaleFactorChanged` updates the scale factor
    /// - `CursorMoved` and `Touch` update the late-latching cursor
    /// - `ThemeChanged` updates the color scheme
    /// - `Focused` and `Occluded`, where the platform announces no change to
    ///   the display preferences (macOS), read them again; they stay the
    ///   app's events, so these return `false`
    ///
    /// With the `a11y` feature, every event is also forwarded to the
    /// accessibility adapter. Call this once per event, from whatever owns
    /// the event loop. [`dispatch_event`](Self::dispatch_event) calls it for
    /// you; [`dispatch_to_tree`](Self::dispatch_to_tree) does not.
    ///
    /// Returns `true` if the event was one of the above, `false` otherwise.
    ///
    /// # Example
    ///
    /// ```ignore
    /// fn window_event(&mut self, event: WindowEvent) {
    ///     renderer.handle_window_event(&event);
    ///
    ///     match event {
    ///         // Handle other events...
    ///     }
    /// }
    /// ```
    pub fn handle_window_event(&mut self, event: &winit::event::WindowEvent) -> bool {
        // AccessKit must see every window event before the app handles it.
        self.window_driver.process_winit_event(event);

        match event {
            winit::event::WindowEvent::Resized(size) => {
                if size.width > 0
                    && size.height > 0
                    && ((size.width, size.height) != self.window_size
                        || self.resize_refusal.is_some())
                {
                    self.window_size = (size.width, size.height);
                    self.pending_resize = Some((size.width, size.height));
                }
                if let Some(inset) = self
                    .macos_chrome
                    .as_ref()
                    .and_then(|c| c.titlebar.as_ref())
                    .and_then(|t| t.traffic_light_inset)
                {
                    self.window_driver.reposition_macos_traffic_lights(inset);
                }
                true
            }
            winit::event::WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.set_scale_factor(*scale_factor as f32);
                if let Some(inset) = self
                    .macos_chrome
                    .as_ref()
                    .and_then(|c| c.titlebar.as_ref())
                    .and_then(|t| t.traffic_light_inset)
                {
                    self.window_driver.reposition_macos_traffic_lights(inset);
                }
                true
            }
            winit::event::WindowEvent::CursorMoved { position, .. } => {
                // Convert physical to logical and update late-latching cursor
                let (x, y) = self.to_logical(position.x as f32, position.y as f32);
                self.cursor.update(x, y);
                true
            }
            winit::event::WindowEvent::CursorLeft { .. } => {
                self.cursor.clear();
                true
            }
            winit::event::WindowEvent::Touch(touch) => {
                // A finger is the pointer on touch platforms: keep the
                // late-latching cursor at the contact point so hover-driven
                // rendering tracks the touch like it tracks the mouse.
                let (x, y) = self.to_logical(touch.location.x as f32, touch.location.y as f32);
                self.cursor.update(x, y);
                true
            }
            winit::event::WindowEvent::ThemeChanged(theme) => {
                if let Some(source) = self.preference_source.as_ref() {
                    let reading = source.reading_on_theme(*theme, self.preferences.system());
                    self.observe_preferences(reading);
                }
                true
            }
            // The app's events too; where the platform announces no change,
            // they are when a change made away from the window shows.
            winit::event::WindowEvent::Focused(true)
            | winit::event::WindowEvent::Occluded(false) => {
                if let Some(reading) = self
                    .preference_source
                    .as_ref()
                    .and_then(crate::platform::preferences::PreferenceSource::reading_on_shown)
                {
                    self.observe_preferences(reading);
                }
                false
            }
            _ => false,
        }
    }

    /// Dispatches a winit event to both the Renderer and a ViewTree in one call.
    ///
    /// This handles everything an application needs for input:
    /// 1. Renderer concerns ([`handle_window_event`](Self::handle_window_event))
    /// 2. ViewTree input dispatch and the platform output it produces
    ///    ([`dispatch_to_tree`](Self::dispatch_to_tree))
    ///
    /// This is for an event loop you write yourself. A runner that already
    /// gives the renderer its part, as [`AppLoop`](crate::app_loop::AppLoop)
    /// does, delivers input with `dispatch_to_tree` instead; this would
    /// repeat that part, resizing the surface twice on every resize.
    ///
    /// Requires the Renderer to have been created with [`from_arc_window`](Self::from_arc_window).
    ///
    /// Returns whether the tree consumed the event, as `dispatch_to_tree`
    /// does.
    ///
    /// # Example
    ///
    /// ```ignore
    /// fn window_event(&mut self, event: WindowEvent) {
    ///     renderer.dispatch_event(&mut view_tree, &event);
    /// }
    /// ```
    pub fn dispatch_event(
        &mut self,
        tree: &mut crate::layout::ViewTree,
        event: &winit::event::WindowEvent,
    ) -> bool {
        self.handle_window_event(event);
        self.dispatch_to_tree(tree, event)
    }

    /// Dispatches a [`StandardCommand`](crate::api::StandardCommand) through
    /// `tree` using the renderer's interaction state (focused view and
    /// ancestors).
    ///
    /// Returns `true` if a view consumed the command.
    pub fn dispatch_command(
        &mut self,
        tree: &mut crate::layout::ViewTree,
        command: crate::api::StandardCommand,
    ) -> bool {
        let consumed = tree.handle_command(&mut self.interaction_state, command);
        if consumed {
            self.window_driver.mark_a11y_dirty();
        }
        consumed
    }

    /// Dispatches a winit event to a ViewTree and applies the platform output
    /// it produces (cursor style, IME state) to the window. The renderer's
    /// own part of the event is the caller's:
    /// [`handle_window_event`](Self::handle_window_event).
    ///
    /// Pass every event, `RedrawRequested` included: focus can change
    /// without input (a programmatic `request_focus`), and each redraw
    /// brings the cursor and IME up to date with it.
    ///
    /// Returns whether the tree consumed the event (see
    /// [`EventResponse`](crate::layout::EventResponse)) — a focused view,
    /// overlay, or engine interaction took it. App-level fallbacks that
    /// share a trigger with tree behavior (an Escape shortcut, system back)
    /// should stand down when this is `true`.
    pub fn dispatch_to_tree(
        &mut self,
        tree: &mut crate::layout::ViewTree,
        event: &winit::event::WindowEvent,
    ) -> bool {
        // Deliver text input queued by the web, Android, or iOS driver before
        // this event, so ordering between committed text and subsequent input holds.
        self.pump_driver_text_input(tree);

        let response = tree.handle_window_event(&mut self.interaction_state, event);
        if let Some(mut output) = response.output {
            self.attach_ime_caret(&mut output);
            self.apply_platform_output(&output);
        } else if matches!(event, winit::event::WindowEvent::RedrawRequested) {
            // Focus can change without an input event (programmatic
            // request_focus). Refreshing per frame closes that gap; every
            // application here is edge-detected, so a quiet frame costs
            // nothing beyond computing the output.
            let mut output = tree.platform_output(&self.interaction_state);
            self.attach_ime_caret(&mut output);
            self.apply_platform_output(&output);
        }
        // Winit focused the canvas if this was a press; DOM focus goes back
        // to its owner before the browser can act on the change: the hidden
        // input while text input is enabled (which also summons the soft
        // keyboard owed by a press, at the release inside the tap's user
        // activation), otherwise the focused view's element.
        #[cfg(target_arch = "wasm32")]
        self.window_driver.settle_dom_focus();

        // Mark accessibility tree dirty on events that can change the tree.
        // Skip passive RedrawRequested and unconsumed CursorMoved: rebuilds
        // already bump `tree.rebuild_counter` (which ResendGate detects), so
        // forcing a full a11y rebuild on every cursor motion or redraw wastes
        // CPU without changing accessibility state.
        let can_affect_a11y = !matches!(
            event,
            winit::event::WindowEvent::RedrawRequested
                | winit::event::WindowEvent::CursorMoved { .. }
        ) || response.consumed;
        if can_affect_a11y {
            self.window_driver.mark_a11y_dirty();
        }

        response.consumed
    }

    /// Fills [`PlatformOutput::ime_cursor_rect`] from the compositor's
    /// rendered caret when the focused view accepts IME input.
    ///
    /// The tree can't produce this itself — caret geometry comes from text
    /// shaping, which happens in the compositor's render path.
    fn attach_ime_caret(&self, output: &mut crate::api::PlatformOutput) {
        if output.ime_allowed {
            output.ime_cursor_rect = self.compositor.ime_caret_rect();
            output.ime_selection_rects = self.compositor.ime_selection_rects();
        }
    }

    /// Dispatches a key or IME event that did not come through winit.
    ///
    /// This is the entry point for text input from sources winit cannot
    /// carry: the web hidden-input driver, host-embedded backends, and tooling
    /// that replays input into a running app (winit's own `KeyEvent` cannot be
    /// constructed outside winit). The event takes the same path as a real
    /// keystroke — tree dispatch, then platform output (cursor, IME state)
    /// applied to the window — and returns whether the tree consumed it.
    pub fn dispatch_text_input(
        &mut self,
        tree: &mut crate::layout::ViewTree,
        event: crate::api::TextInputEvent,
    ) -> bool {
        let consumed = match event {
            crate::api::TextInputEvent::Ime(e) => {
                tree.handle_ime_event(&self.interaction_state, e);
                false
            }
            crate::api::TextInputEvent::Key(e) => {
                tree.handle_key_event(&mut self.interaction_state, e)
            }
        };

        // Text edits move the caret and can change focus-derived state.
        let mut output = tree.platform_output(&self.interaction_state);
        self.attach_ime_caret(&mut output);
        self.apply_platform_output(&output);
        self.window_driver.mark_a11y_dirty();

        consumed
    }

    /// Applies cursor and IME state from `output` to the active window driver
    /// (winit window, web canvas driver, or host [`PlatformBackend`](crate::backend::PlatformBackend)).
    ///
    /// Non-winit hosts that feed pointer/key events directly to a
    /// [`ViewTree`](crate::layout::ViewTree) can pass the resulting
    /// [`PlatformOutput`](crate::api::PlatformOutput) here (or call
    /// [`sync_platform_output`](Self::sync_platform_output)) to forward cursor
    /// and IME changes with automatic edge detection.
    pub fn apply_platform_output(&mut self, output: &crate::api::PlatformOutput) {
        self.window_driver
            .apply_platform_output(output, self.scale_factor);
    }

    /// Computes [`PlatformOutput`](crate::api::PlatformOutput) from `tree`,
    /// attaches the compositor's latest IME caret and selection geometry, and
    /// applies it to the active window driver.
    pub fn sync_platform_output(&mut self, tree: &crate::layout::ViewTree) {
        let mut output = tree.platform_output(&self.interaction_state);
        self.attach_ime_caret(&mut output);
        self.apply_platform_output(&output);
    }

    /// Moves the Android activity's task to the background (`moveTaskToBack(true)`).
    ///
    /// Runners call this when a system Back press is unconsumed at the root
    /// screen (or on `request_close()`) instead of exiting the winit event
    /// loop: exiting `android_main` finishes `NativeActivity` while keeping
    /// the Linux process warm, which trips winit's one-shot
    /// `EVENT_LOOP_CREATED` guard on relaunch.
    #[cfg(target_os = "android")]
    pub fn move_android_task_to_back(&self) -> bool {
        match &self.window_driver {
            super::window_driver::WindowDriver::Winit(driver) => driver
                .android_app
                .as_ref()
                .is_some_and(lumina_android_platform::move_task_to_back),
            _ => false,
        }
    }

    /// Captures the Android `AndroidApp` handle from the active event loop,
    /// registers it for Android platform services, initializes the
    /// `AndroidIme` driver on the active `WinitDriver`, and refreshes system
    /// preferences now that the `Activity` is reachable.
    #[cfg(target_os = "android")]
    fn attach_android_app(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        use winit::platform::android::ActiveEventLoopExtAndroid;
        let app = event_loop.android_app().clone();
        crate::platform::android::register_android_app(app.clone());
        if let super::window_driver::WindowDriver::Winit(driver) = &mut self.window_driver {
            driver.attach_android_app(app);
        }
        self.observe_preferences(crate::platform::preferences::detect());
    }

    /// Drains queued text input from the active platform driver into `tree`.
    fn pump_driver_text_input(&mut self, tree: &mut crate::layout::ViewTree) {
        for event in self.window_driver.drain_text_input() {
            self.dispatch_text_input(tree, event);
        }
    }

    /// Updates the cursor position for late-latching effects.
    ///
    /// This is called automatically by [`handle_window_event`](Self::handle_window_event)
    /// for `CursorMoved` events, but can be called manually if needed.
    ///
    /// Coordinates should be in logical pixels.
    #[inline]
    pub fn update_cursor(&self, x: f32, y: f32) {
        self.cursor.update(x, y);
    }

    /// Returns a reference to the internal cursor position.
    ///
    /// This is used automatically by [`Frame`] for cursor-relative effects.
    /// You can also use this for custom late-latching scenarios.
    #[inline]
    pub fn cursor(&self) -> &CursorPosition {
        &self.cursor
    }

    /// Converts physical pixel coordinates to logical coordinates.
    ///
    /// Use this to convert mouse/touch positions from window events
    /// (which are in physical pixels) to the logical coordinate system
    /// used by Lumina for layout and hit testing.
    ///
    /// # Example
    ///
    /// ```ignore
    /// WindowEvent::CursorMoved { position, .. } => {
    ///     let (x, y) = renderer.to_logical(position.x as f32, position.y as f32);
    ///     // Use (x, y) for hit testing against view bounds
    /// }
    /// ```
    #[inline]
    pub fn to_logical(&self, physical_x: f32, physical_y: f32) -> (f32, f32) {
        (
            physical_x / self.scale_factor,
            physical_y / self.scale_factor,
        )
    }

    /// Returns a reference to the underlying Compositor.
    ///
    /// Use this for advanced rendering scenarios that need direct
    /// Compositor access (e.g., custom render passes, overlay compositing).
    #[inline]
    pub fn compositor(&self) -> &Compositor {
        &self.compositor
    }

    /// What the last presented frame dropped or drew approximately: an
    /// empty report when it drew everything its scene asked for.
    ///
    /// A window always presents what it drew; this is how to see what it
    /// could not. Each kind is also logged once, as a warning, on the first
    /// frame it appears.
    pub fn last_fidelity_report(&self) -> crate::compositor::FidelityReport {
        self.last_fidelity
    }

    /// Returns a mutable reference to the underlying Compositor.
    ///
    /// Use this for advanced operations like:
    /// - Accessing the glyph atlas: `renderer.compositor_mut().glyph_atlas_mut()`
    /// - Custom text rendering: `renderer.compositor_mut().text_renderer_mut()`
    /// - Manual render control: `renderer.compositor_mut().render(...)`
    #[inline]
    pub fn compositor_mut(&mut self) -> &mut Compositor {
        &mut self.compositor
    }

    /// Loads a font from raw bytes (TTF/OTF/TTC/WOFF/WOFF2).
    ///
    /// See [`Compositor::load_font`] for the full contract. On top of it,
    /// this requests a window redraw so text already on screen re-renders
    /// with the new coverage without waiting for other input.
    #[cfg(feature = "text")]
    pub fn load_font(&mut self, data: &[u8]) -> Result<bool, crate::CompositorError> {
        self.load_fonts(&[data]).map(|loaded| loaded > 0)
    }

    /// Loads multiple fonts at once. Returns how many were accepted.
    ///
    /// See [`Compositor::load_fonts`]. Requests a window redraw when at
    /// least one font was accepted.
    #[cfg(feature = "text")]
    pub fn load_fonts(&mut self, fonts: &[&[u8]]) -> Result<usize, crate::CompositorError> {
        let loaded = self.compositor.load_fonts(fonts)?;
        if loaded > 0 {
            self.window_driver.request_redraw();
        }
        Ok(loaded)
    }

    /// Sets the OpenType features every run in `family` is shaped with
    /// unless the run sets the same tag itself.
    ///
    /// See [`Compositor::set_family_default_features`] for the contract.
    /// Requests a window redraw so text already on screen reshapes.
    #[cfg(feature = "text")]
    pub fn set_family_default_features(
        &mut self,
        family: impl Into<String>,
        features: crate::api::FontFeatures,
    ) -> Result<(), crate::CompositorError> {
        self.compositor
            .set_family_default_features(family, features)?;
        self.window_driver.request_redraw();
        Ok(())
    }

    /// Enables on-demand font fallback backed by Google Fonts' CDN.
    ///
    /// From then on, whenever text shapes to `.notdef` (no loaded font
    /// covers a codepoint), the responsible Noto family is looked up in a
    /// built-in script table, its slice manifest is fetched from
    /// `fonts.googleapis.com` (once per family), the covering WOFF2 slice
    /// is fetched from `fonts.gstatic.com`, loaded, and the affected text
    /// reshapes — the same progressive behavior as a webfont swap. A user
    /// who never types a script never downloads it; slices are ~15–120 KB
    /// and HTTP-cached across sessions.
    ///
    /// The shaping locale picks the Han-unification family (SC/TC/JP/KR),
    /// so set
    /// [`CompositorBuilder::locale`](crate::CompositorBuilder::locale) for
    /// apps targeting a specific CJK audience; the default is the browser's
    /// `navigator.language` — the typing user's own language.
    ///
    /// **Privacy:** this contacts Google's CDN from the user's browser,
    /// disclosing their IP to Google. Deployments that must not do that
    /// (e.g. strict GDPR readings) should self-host their fallback fonts
    /// and use [`enable_font_fallback_with`](Self::enable_font_fallback_with)
    /// instead.
    ///
    /// Returns `Err(CompositorError::TextNotEnabled)` when the renderer was
    /// built without text support.
    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    pub fn enable_font_fallback(&mut self) -> Result<(), crate::CompositorError> {
        let locale = self.text_locale()?;
        self.install_font_fallback(crate::web::WebFontFallback::google_fonts(locale));
        Ok(())
    }

    /// Enables on-demand font fallback over an explicit slice manifest —
    /// the self-hosted alternative to
    /// [`enable_font_fallback`](Self::enable_font_fallback).
    ///
    /// Same behavior, but every fetchable URL comes from `manifest`, so no
    /// third party is contacted. Slices may be TTF, OTF, or WOFF2 (files
    /// straight from google-webfonts-helper serve unmodified). Each slice
    /// is fetched once. A fetch that fails for want of a network (or on a
    /// 408, 429 or 5xx) is retried with a backoff for as long as it keeps
    /// failing; one the server refuses, such as a 404, is not repeated.
    ///
    /// Returns `Err(CompositorError::TextNotEnabled)` when the renderer was
    /// built without text support.
    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    pub fn enable_font_fallback_with(
        &mut self,
        manifest: crate::text::FontSliceManifest,
    ) -> Result<(), crate::CompositorError> {
        let locale = self.text_locale()?;
        self.install_font_fallback(crate::web::WebFontFallback::with_manifest(manifest, locale));
        Ok(())
    }

    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    fn text_locale(&self) -> Result<String, crate::CompositorError> {
        Ok(self
            .compositor
            .text_renderer()
            .ok_or(crate::CompositorError::TextNotEnabled)?
            .locale()
            .to_string())
    }

    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    fn install_font_fallback(&mut self, fallback: crate::web::WebFontFallback) {
        self.font_fallback = Some(fallback);
        self.install_font_fallback_redraw_hook();
    }

    /// Points the fallback's wake-on-arrival hook at the current window.
    /// Split from installation because either side can exist first: enable
    /// before `set_window` (setup callbacks) or after.
    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    fn install_font_fallback_redraw_hook(&mut self) {
        if let (Some(fallback), Some(window)) =
            (&self.font_fallback, self.window_driver.winit_window())
        {
            let wake = Arc::clone(window);
            fallback.set_redraw_hook(move || wake.request_redraw());
        }
    }

    /// Loads fonts that finished fetching since the last call, and says
    /// whether any did. Called before a frame measures text
    /// ([`layout_view_tree`](Self::layout_view_tree)), so its layout and its
    /// glyphs use the same fonts, and again as the frame presents.
    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    fn apply_arrived_fallback_fonts(&mut self) -> bool {
        self.font_fallback
            .as_mut()
            .is_some_and(|fallback| fallback.apply_arrived(&mut self.compositor))
    }

    /// Turns codepoints that shaped to `.notdef` this frame into slice
    /// fetches. Called at frame end, after shaping has run.
    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    fn request_missing_font_coverage(&mut self) {
        let Some(fallback) = &mut self.font_fallback else {
            return;
        };
        let Some(text_renderer) = self.compositor.text_renderer_mut() else {
            return;
        };
        let missing = text_renderer.take_missing_coverage();
        if !missing.is_empty() {
            fallback.request_missing(&missing);
        }
    }

    /// Maps window coordinates to a byte offset in text with edit decorations.
    ///
    /// Convenience wrapper for [`Compositor::text_hit_test`].
    ///
    /// # Arguments
    /// * `key` - The cache key (view key used in `.text_edit_info()`)
    /// * `window_x` - X coordinate in logical pixels
    /// * `window_y` - Y coordinate in logical pixels
    #[cfg(feature = "text")]
    pub fn text_hit_test(&self, key: &str, window_x: f32, window_y: f32) -> Option<usize> {
        self.compositor.text_hit_test(key, window_x, window_y)
    }

    /// Returns a reference to the text hit-test caches.
    ///
    /// Convenience wrapper for [`Compositor::text_hit_caches`].
    #[cfg(feature = "text")]
    pub fn text_hit_caches(&self) -> &std::collections::HashMap<String, crate::TextHitCache> {
        self.compositor.text_hit_caches()
    }

    /// Returns a reference to the interaction state.
    ///
    /// The Renderer manages an [`InteractionContext`] internally for ViewTree
    /// rendering. This provides zero-cost interaction state management - users
    /// who don't need external state control get the same behavior automatically.
    ///
    /// For advanced use cases (multiple independent ViewTrees with separate
    /// interaction state), create and manage your own `InteractionContext`.
    #[inline]
    pub fn interaction_state(&self) -> &InteractionContext {
        &self.interaction_state
    }

    /// Returns a mutable reference to the interaction state.
    ///
    /// Use this to directly manipulate hover, focus, pressed, or animation states
    /// when you need programmatic control over ViewTree interactions.
    #[inline]
    pub fn interaction_state_mut(&mut self) -> &mut InteractionContext {
        &mut self.interaction_state
    }

    /// Returns a reference to the texture manager.
    ///
    /// Use this to query texture information without needing mutable access.
    #[inline]
    pub fn textures(&self) -> &TextureManager {
        &self.textures
    }

    /// Returns a mutable reference to the texture manager.
    ///
    /// Use this for:
    /// - Loading textures: `renderer.textures_mut().load_png(...)`
    /// - Updating textures: `renderer.textures_mut().update(...)`
    /// - Creating procedural textures: `renderer.textures_mut().create_procedural(...)`
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Load a texture
    /// let layout = renderer.compositor().texture_bind_group_layout().unwrap();
    /// let tex_id = renderer.textures_mut().load_png(
    ///     renderer.device(),
    ///     renderer.queue(),
    ///     layout,
    ///     include_bytes!("assets/icon.png"),
    ///     Some("Icon"),
    /// )?;
    ///
    /// // Use in a quad
    /// let quad = Quad::new()
    ///     .at(100.0, 100.0)
    ///     .size(64.0, 64.0)
    ///     .with_texture(tex_id, 1.0);
    /// ```
    #[inline]
    pub fn textures_mut(&mut self) -> &mut TextureManager {
        &mut self.textures
    }

    /// Returns the texture bind group layout from the compositor.
    ///
    /// This is a convenience method equivalent to
    /// `renderer.compositor().texture_bind_group_layout()`.
    ///
    /// Returns `None` if the compositor hasn't been initialized yet.
    #[inline]
    pub fn texture_bind_group_layout(&self) -> Option<&wgpu::BindGroupLayout> {
        self.compositor.texture_bind_group_layout()
    }

    /// Creates a procedural texture using a generator function.
    ///
    /// This is a convenience method that avoids borrow conflicts when loading
    /// textures. Equivalent to calling `textures_mut().create_procedural()`
    /// with the device, queue, and layout.
    ///
    /// Returns `None` if the compositor hasn't been initialized, and
    /// [`TextureError::TooLarge`](crate::backend::textures::TextureError::TooLarge)
    /// for a size the device cannot hold.
    pub fn create_procedural_texture<F>(
        &mut self,
        width: u32,
        height: u32,
        generator: F,
        label: Option<&str>,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>>
    where
        F: Fn(u32, u32) -> [u8; 4],
    {
        let layout = self.compositor.texture_bind_group_layout()?;
        Some(self.textures.create_procedural(
            &self.device,
            &self.queue,
            layout,
            width,
            height,
            generator,
            label,
        ))
    }

    /// Loads a texture from raw RGBA pixel data.
    ///
    /// This is a convenience method that avoids borrow conflicts when loading
    /// textures. Equivalent to calling `textures_mut().load_rgba()` with the
    /// device, queue, and layout.
    ///
    /// Returns `None` if the compositor hasn't been initialized, and
    /// [`TextureError::TooLarge`](crate::backend::textures::TextureError::TooLarge)
    /// or [`TextureError::SizeMismatch`](crate::backend::textures::TextureError::SizeMismatch)
    /// for pixels the device cannot hold or that are not `width` × `height`.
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

    /// Loads a texture from raw RGBA pixel data with options.
    ///
    /// This is a convenience method that avoids borrow conflicts when loading
    /// textures. Use this for mipmapped textures.
    ///
    /// Returns `None` if the compositor hasn't been initialized; errors as
    /// [`load_rgba_texture`](Self::load_rgba_texture).
    pub fn load_rgba_texture_with_options(
        &mut self,
        width: u32,
        height: u32,
        pixels: &[u8],
        label: Option<&str>,
        options: crate::backend::textures::TextureOptions,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>> {
        let layout = self.compositor.texture_bind_group_layout()?;
        Some(self.textures.load_rgba_with_options(
            &self.device,
            &self.queue,
            layout,
            width,
            height,
            pixels,
            label,
            options,
        ))
    }

    /// Loads an SVG and rasterizes it to a texture at the specified size.
    ///
    /// Convenience wrapper around [`TextureManager::load_svg`] that provides
    /// device, queue, and layout automatically.
    ///
    /// Returns `None` if the compositor hasn't been initialized.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let icon = renderer.load_svg_texture(
    ///     include_bytes!("assets/icon.svg"),
    ///     24, 24, 2.0,
    ///     Some("Settings Icon"),
    /// )?;
    /// ```
    #[cfg(feature = "svg")]
    #[allow(clippy::too_many_arguments)]
    pub fn load_svg_texture(
        &mut self,
        svg_data: &[u8],
        width: u32,
        height: u32,
        scale_factor: f32,
        label: Option<&str>,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>> {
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
    /// their laid-out physical size.
    ///
    /// Call after [`layout_view_tree`](Self::layout_view_tree) each frame,
    /// before quads are generated. Results are cached by content (and size,
    /// for SVG), so steady-state frames only walk the tree and hit the cache.
    /// Views whose bytes fail to decode are skipped with a warning and render
    /// no image.
    pub fn resolve_images(&mut self, tree: &mut crate::layout::ViewTree) {
        // The pixels the frame draws, which a fitted window has fewer of.
        let scale = self.compositor.scale_factor();
        super::image_resolve::resolve_images(
            &mut self.textures,
            &self.device,
            &self.queue,
            self.compositor.texture_bind_group_layout(),
            tree,
            scale,
            true,
        );
    }

    /// Loads an animated image (GIF, APNG, or animated WebP) from encoded bytes
    /// and returns a managed [`TextureId`](crate::api::TextureId).
    ///
    /// Returns `None` if the compositor hasn't been initialized.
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
    ///
    /// Returns `None` if the compositor hasn't been initialized.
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

    /// Advances all active animated textures by `dt`, uploading only textures
    /// whose displayed frame changed. Returns `true` if any texture updated.
    pub fn advance_animated_textures(&mut self, dt: std::time::Duration) -> bool {
        self.textures.advance_animated_textures(&self.queue, dt)
    }

    /// Returns the shortest remaining duration until any active animated
    /// texture needs to advance to its next frame, or `None` when idle.
    pub fn next_animated_texture_wake(&self) -> Option<std::time::Duration> {
        self.textures.next_animated_texture_wake()
    }

    /// Pauses or resumes an animated texture.
    pub fn set_animated_playing(&mut self, id: crate::api::TextureId, playing: bool) -> bool {
        self.textures.set_animated_playing(id, playing)
    }

    /// Overrides the [`LoopMode`](crate::LoopMode) of an animated texture.
    pub fn set_animated_loop_mode(
        &mut self,
        id: crate::api::TextureId,
        mode: crate::backend::textures::LoopMode,
    ) -> bool {
        self.textures.set_animated_loop_mode(id, mode)
    }

    /// Sets the playback speed multiplier (`1.0` = real time) of an animated
    /// texture.
    pub fn set_animated_speed(&mut self, id: crate::api::TextureId, speed: f32) -> bool {
        self.textures.set_animated_speed(id, speed)
    }

    /// Pins an animated texture to an explicit frame (`Some(index)`) or clears
    /// the override (`None`), uploading immediately on frame change.
    pub fn set_animated_frame(
        &mut self,
        id: crate::api::TextureId,
        frame: Option<usize>,
    ) -> Result<bool, crate::backend::textures::TextureError> {
        self.textures.set_animated_frame(&self.queue, id, frame)
    }

    /// Returns a read-only playback snapshot for an animated texture.
    pub fn animated_texture_info(
        &self,
        id: crate::api::TextureId,
    ) -> Option<crate::backend::textures::AnimatedTextureInfo> {
        self.textures.animated_texture_info(id)
    }

    /// Loads a texture from encoded image bytes (PNG, JPEG, BMP, GIF, TIFF, etc.).
    ///
    /// This is a general-purpose image loader that supports any format the [`image`]
    /// crate can decode. For PNG-only data, this is equivalent to using `load_png`
    /// on the texture manager directly.
    ///
    /// Returns `None` if the compositor hasn't been initialized.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let photo = renderer.load_image(
    ///     include_bytes!("assets/photo.jpg"),
    ///     Some("Photo"),
    /// )?.unwrap();
    /// ```
    #[cfg(feature = "raster-images")]
    pub fn load_image(
        &mut self,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>> {
        let layout = self.compositor.texture_bind_group_layout()?;
        Some(
            self.textures
                .load_image(&self.device, &self.queue, layout, bytes, label),
        )
    }

    /// Loads a texture from encoded image bytes with options.
    ///
    /// Like [`load_image`](Self::load_image), but accepts [`TextureOptions`](crate::backend::textures::TextureOptions) for
    /// mipmapping and other settings.
    ///
    /// Returns `None` if the compositor hasn't been initialized.
    #[cfg(feature = "raster-images")]
    pub fn load_image_with_options(
        &mut self,
        bytes: &[u8],
        label: Option<&str>,
        options: crate::backend::textures::TextureOptions,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>> {
        let layout = self.compositor.texture_bind_group_layout()?;
        Some(self.textures.load_image_with_options(
            &self.device,
            &self.queue,
            layout,
            bytes,
            label,
            options,
        ))
    }

    /// Loads a texture from an image file on disk.
    ///
    /// Reads the file and decodes it using the [`image`] crate. Supports PNG, JPEG,
    /// BMP, GIF, TIFF, and other common formats.
    ///
    /// Returns `None` if the compositor hasn't been initialized.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let texture = renderer.load_image_file(
    ///     "assets/background.jpg",
    ///     Some("Background"),
    /// )?.unwrap();
    /// ```
    #[cfg(feature = "raster-images")]
    pub fn load_image_file(
        &mut self,
        path: impl AsRef<std::path::Path>,
        label: Option<&str>,
    ) -> Option<Result<crate::api::TextureId, crate::backend::textures::TextureError>> {
        let bytes = match std::fs::read(path.as_ref()) {
            Ok(b) => b,
            Err(e) => {
                return Some(Err(crate::backend::textures::TextureError::Decode(
                    format!("failed to read file: {e}"),
                )));
            }
        };
        self.load_image(&bytes, label)
    }

    /// Begins a new frame for rendering.
    ///
    /// Returns a [`Frame`] builder that collects draw commands. Call `.present()`
    /// on the frame to execute all commands and display the result.
    ///
    /// # Arguments
    /// * `clear_color` - Background color to clear with
    /// * `time` - Current time in seconds for animated effects, such as
    ///   [`FramePacer::time`](crate::FramePacer::time). `f64`, so continuous
    ///   animations keep sub-millisecond steps however long the app runs.
    ///
    /// # Errors
    /// Returns an error if the surface texture cannot be acquired.
    ///
    /// # Example
    /// ```no_run
    /// # use lumina::Renderer;
    /// # fn example(renderer: &mut Renderer, quads: &[lumina::Quad]) -> Result<(), lumina::backend::RenderError> {
    /// renderer.frame(wgpu::Color::BLACK, 0.0)?
    ///     .quads(quads)
    ///     .present()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn frame(
        &mut self,
        clear_color: wgpu::Color,
        time: f64,
    ) -> Result<Frame<'_, 'window>, RenderError> {
        if let Some((w, h)) = self.pending_resize.take() {
            self.resize(w, h);
        }
        if let Some(refusal) = &self.resize_refusal {
            return Err(CompositorError::OverDeviceLimit(refusal.clone()).into());
        }
        if let Some(reading) = self
            .preference_source
            .as_ref()
            .and_then(crate::platform::preferences::PreferenceSource::changed_reading)
        {
            self.observe_preferences(reading);
        }
        let (output, view) = match &self.surface {
            RenderSurface::Window { surface, .. } => {
                // Acquire surface texture upfront. Under FIFO vsync this blocks until
                // the next display refresh; exclude that passive sleep from the
                // profiler's active wall time so budgets measure real CPU work.
                #[cfg(feature = "profiler")]
                let acquire_start = web_time::Instant::now();
                let surface_result = surface.get_current_texture();
                #[cfg(feature = "profiler")]
                self.compositor
                    .profiler
                    .exclude_wait(acquire_start.elapsed());

                let frame = match surface_result {
                    wgpu::CurrentSurfaceTexture::Success(frame)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
                    wgpu::CurrentSurfaceTexture::Timeout => {
                        #[cfg(feature = "profiler")]
                        self.compositor.profiler.cancel_frame();
                        return Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout));
                    }
                    wgpu::CurrentSurfaceTexture::Outdated => {
                        // Reconfigure the surface so the next get_current_texture()
                        // returns a texture matching the current config dimensions.
                        surface.configure(&self.device, &self.surface_config);
                        #[cfg(feature = "profiler")]
                        self.compositor.profiler.cancel_frame();
                        return Err(RenderError::SurfaceAcquire(SurfaceFailure::Outdated));
                    }
                    wgpu::CurrentSurfaceTexture::Lost => {
                        #[cfg(feature = "profiler")]
                        self.compositor.profiler.cancel_frame();
                        return Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost));
                    }
                    wgpu::CurrentSurfaceTexture::Occluded => {
                        #[cfg(feature = "profiler")]
                        self.compositor.profiler.cancel_frame();
                        return Err(RenderError::SurfaceOccluded);
                    }
                    wgpu::CurrentSurfaceTexture::Validation => {
                        #[cfg(feature = "profiler")]
                        self.compositor.profiler.cancel_frame();
                        return Err(RenderError::SurfaceAcquire(SurfaceFailure::Validation));
                    }
                };
                let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(self.render_format),
                    ..Default::default()
                });
                (FrameOutput::Surface(frame), view)
            }
            RenderSurface::Offscreen { target } => {
                let view = target.texture.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(self.render_format),
                    ..Default::default()
                });
                (FrameOutput::Offscreen, view)
            }
            RenderSurface::Detached => {
                #[cfg(feature = "profiler")]
                self.compositor.profiler.cancel_frame();
                return Err(RenderError::SurfaceDetached);
            }
        };
        let dt = self
            .last_frame_time
            .replace(time)
            .map_or(0.0, |previous| (time - previous).max(0.0) as f32);

        Ok(Frame {
            renderer: self,
            output,
            view,
            clear_color,
            time,
            dt,
            interpolation_alpha: 1.0,
            scene: FrameScene::default(),
            cursor: None, // None means use renderer's internal cursor
            texture: None,
            texture_id: None,
        })
    }

    /// Queues text for rendering in the next frame.
    ///
    /// Returns a [`TextBuilder`](crate::compositor::TextBuilder) for configuring the text. Call `.queue()` to
    /// add the text to the render queue, which will be automatically rendered
    /// when `frame().present()` is called.
    ///
    /// Requires the `text` feature.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::api::Color;
    ///
    /// renderer.text("Hello, World!")
    ///     .at(100.0, 50.0)
    ///     .size(24.0)
    ///     .color(Color::WHITE)
    ///     .queue();
    ///
    /// renderer.frame(wgpu::Color::BLACK, 0.0)?
    ///     .quads(&quads)
    ///     .present()?;  // Queued text is automatically rendered
    /// ```
    #[cfg(feature = "text")]
    pub fn text(&mut self, content: &str) -> CompositorTextBuilder<'_> {
        self.compositor.text(content)
    }

    /// Clears all queued text.
    ///
    /// This is called automatically after `frame().present()`, but can be
    /// called manually if you want to discard queued text without rendering.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn clear_text_queue(&mut self) {
        self.compositor.clear_text_queue()
    }

    /// Installs the text measurer used for ViewTree layout.
    ///
    /// Builds without the `text` feature have no glyph pipeline to measure
    /// with, so `Text` views default to zero intrinsic size. If you render
    /// pre-rasterized text (the embedded-minimal pattern), install a measurer
    /// that returns your assets' real metrics and `Text` views will lay out
    /// at their true size.
    ///
    /// Only exists without the `text` feature — text builds measure with the
    /// internal text renderer.
    #[cfg(not(feature = "text"))]
    pub fn set_text_measurer(&mut self, measurer: impl crate::layout::TextMeasurer + 'static) {
        self.text_measurer = Some(Box::new(measurer));
    }

    /// Lays out one frame of a ViewTree using the internal text measurer.
    ///
    /// Runs [`InteractionContext::layout_frame`](crate::layout::InteractionContext::layout_frame)
    /// against the renderer's interaction state: the tree as written, any size
    /// transitions in flight (their springs advance by `dt`, the seconds this
    /// frame advances), the overlays, then interaction springs for new views
    /// and presence. Without the `text` feature, measurement uses the measurer
    /// installed via `set_text_measurer` (available when `text` is disabled), or
    /// measures text as zero-size if none is installed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// renderer.layout_view_tree(&mut tree, window_width, window_height, dt)?;
    /// renderer.frame(clear, time)?.view_tree(&tree).present()?;
    /// ```
    pub fn layout_view_tree(
        &mut self,
        tree: &mut crate::layout::ViewTree,
        width: f32,
        height: f32,
        dt: f32,
    ) -> Result<(), crate::layout::LayoutError> {
        // Automatically sync scale factor so users don't have to
        tree.set_scale_factor(self.scale_factor);
        // Dispatch any touch long-press whose timer matured during this frame.
        tree.poll_touch_long_press(&mut self.interaction_state);
        // Text tiers resolve against the app's tokens before text is measured,
        // and their motion profile is the ambient spring.
        tree.set_design_tokens(self.design_tokens);
        tree.set_motion_preference(self.preferences().motion);
        // A fallback font that arrived since the last frame must be loaded
        // before text is measured: loaded at present instead, it would draw
        // its glyphs into boxes laid out for the missing ones.
        #[cfg(all(target_arch = "wasm32", feature = "text"))]
        self.apply_arrived_fallback_fonts();

        #[cfg(feature = "text")]
        let result = {
            let text_renderer = self
                .compositor
                .text_renderer_mut()
                .ok_or(crate::layout::LayoutError::TextMeasurerNotAvailable)?;
            self.interaction_state
                .layout_frame(tree, width, height, dt, text_renderer)
        };
        #[cfg(not(feature = "text"))]
        let result = match self.text_measurer.as_mut() {
            Some(measurer) => self
                .interaction_state
                .layout_frame(tree, width, height, dt, measurer),
            None => {
                self.interaction_state
                    .layout_frame(tree, width, height, dt, &mut ZeroTextMeasurer)
            }
        };
        if result.is_ok() {
            let stamp = (
                std::ptr::from_ref(tree) as usize,
                tree.rebuild_counter(),
                width.to_bits(),
                height.to_bits(),
            );
            if !self.laid_out_this_frame.contains(&stamp) {
                self.laid_out_this_frame.push(stamp);
            }
        }
        result
    }

    pub(super) fn was_laid_out_this_frame(
        &self,
        tree: &crate::layout::ViewTree,
        width: f32,
        height: f32,
    ) -> bool {
        let stamp = (
            std::ptr::from_ref(tree) as usize,
            tree.rebuild_counter(),
            width.to_bits(),
            height.to_bits(),
        );
        self.laid_out_this_frame.contains(&stamp)
    }

    pub(super) fn clear_laid_out_this_frame(&mut self) {
        self.laid_out_this_frame.clear();
    }

    /// Runs text-measured layout on any overlays installed after
    /// [`layout_view_tree`](Self::layout_view_tree) (e.g., from an `after_layout` hook).
    ///
    /// Returns `Ok(true)` when at least one pending overlay was laid out.
    pub fn layout_pending_overlays(
        &mut self,
        tree: &mut crate::layout::ViewTree,
        width: f32,
        height: f32,
    ) -> Result<bool, crate::layout::LayoutError> {
        #[cfg(feature = "text")]
        {
            let text_renderer = self
                .compositor
                .text_renderer_mut()
                .ok_or(crate::layout::LayoutError::TextMeasurerNotAvailable)?;
            tree.layout_pending_overlays_with_text(width, height, text_renderer)
        }
        #[cfg(not(feature = "text"))]
        match self.text_measurer.as_mut() {
            Some(measurer) => tree.layout_pending_overlays_with_text(width, height, measurer),
            None => tree.layout_pending_overlays_with_text(width, height, &mut ZeroTextMeasurer),
        }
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
    /// Requires the renderer to be created with feedback support.
    /// Use [`RendererConfig::with_feedback()`](crate::backend::RendererConfig::with_feedback) or [`Renderer::new_with_feedback()`].
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::FeedbackConfig;
    ///
    /// // Classic tunnel effect
    /// renderer.enable_feedback(FeedbackConfig::tunnel())?;
    ///
    /// // Simple motion trails
    /// renderer.enable_feedback(FeedbackConfig::trails())?;
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an error if feedback support was not enabled during creation.
    pub fn enable_feedback(&mut self, config: FeedbackConfig) -> Result<(), RenderError> {
        self.compositor
            .enable_feedback(config)
            .map_err(RenderError::from)
    }

    /// Disables feedback effects.
    ///
    /// After calling this, no feedback pass will be rendered and the current
    /// frame will not be fed back to the next frame.
    pub fn disable_feedback(&mut self) {
        self.compositor.disable_feedback()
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
    /// renderer.update_feedback(config);
    /// ```
    pub fn update_feedback(&mut self, config: FeedbackConfig) {
        self.compositor.update_feedback(config)
    }

    /// Returns true if feedback effects are currently enabled.
    pub fn feedback_enabled(&self) -> bool {
        self.compositor.feedback_enabled()
    }

    /// Returns the current feedback configuration, or None if disabled.
    pub fn feedback_config(&self) -> Option<&FeedbackConfig> {
        self.compositor.feedback_config()
    }

    /// Returns true if feedback support was enabled during creation.
    pub fn has_feedback_support(&self) -> bool {
        self.compositor.has_feedback_support()
    }

    /// Clears the feedback buffers.
    ///
    /// Call this to reset accumulated feedback effects (e.g., when starting
    /// a new visualization or changing scenes).
    pub fn clear_feedback(&mut self) {
        self.compositor.clear_feedback()
    }

    /// Enables all blur algorithm pipelines (Gaussian, Kawase, DualFilter).
    ///
    /// By default, only Kawase blur is enabled. Call this method if you need
    /// to switch between blur algorithms at runtime.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Enable all blur algorithms for a demo that lets users switch
    /// renderer.enable_all_blur_algorithms()?;
    ///
    /// // Now Gaussian, Kawase, and DualFilter all work
    /// renderer.compositor_mut().set_backdrop_config(BackdropConfig {
    ///     algorithm: BlurAlgorithm::Gaussian,
    ///     ..Default::default()
    /// });
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an error if pipeline compilation fails.
    pub fn enable_all_blur_algorithms(&mut self) -> Result<(), RenderError> {
        use crate::backend::pipelines::{Pipeline, PipelineSet};
        self.compositor
            .prewarm_pipelines(
                &self.device,
                &self.queue,
                PipelineSet::empty()
                    .with(Pipeline::Blur)
                    .with(Pipeline::DualFilter),
            )
            .map_err(RenderError::from)
    }
}

/// Window-based and offscreen renderer constructors.
impl Renderer<'static> {
    /// Creates an offscreen renderer without an OS window or swapchain surface.
    ///
    /// Frames render into an internal `COPY_SRC | RENDER_ATTACHMENT` texture of
    /// `width × height` physical pixels at `scale_factor` so `App::render`
    /// and [`Renderer::request_screenshot`] / [`Renderer::take_screenshot`] run
    /// identically without touching a display server.
    ///
    /// Respects `LUMINA_ADAPTER` for deterministic GPU selection.
    ///
    /// # Errors
    /// Returns an error if no matching GPU adapter is available, device
    /// creation fails, or offscreen target allocation exceeds device limits.
    pub async fn new_headless(
        width: u32,
        height: u32,
        scale_factor: f32,
        config: RendererConfig,
    ) -> Result<Self, RenderError> {
        let width = width.max(1);
        let height = height.max(1);
        let scale_factor = scale_factor.max(0.001);
        let _span = tracing::info_span!(
            "Renderer::init_headless",
            width,
            height,
            scale_factor,
            enable_feedback = config.enable_feedback,
        )
        .entered();

        let pin = crate::backend::headless::HeadlessAdapter::from_env();
        let (instance, adapter) = crate::backend::headless::select_instance_and_adapter(&pin)
            .await
            .map_err(|err| {
                tracing::warn!(%err, "headless adapter selection failed");
                RenderError::AdapterRequest
            })?;
        let (device, queue) = Self::request_device(&adapter).await?;

        #[cfg(feature = "hdr")]
        let (surface_format, render_format, color_space, active_color_gamut, display) =
            if config.color_gamut == crate::api::ColorGamut::DisplayP3 {
                (
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    wgpu::SurfaceColorSpace::DisplayP3,
                    crate::api::ColorGamut::DisplayP3,
                    crate::api::DisplayTarget::new(crate::api::DisplayEncoding::DisplayP3),
                )
            } else {
                (
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    wgpu::SurfaceColorSpace::Srgb,
                    crate::api::ColorGamut::Srgb,
                    crate::api::DisplayTarget::new(crate::api::DisplayEncoding::Srgb),
                )
            };
        #[cfg(not(feature = "hdr"))]
        let (surface_format, render_format, color_space, active_color_gamut, resolve_encoding) =
            if config.color_gamut == crate::api::ColorGamut::DisplayP3 {
                (
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    wgpu::SurfaceColorSpace::DisplayP3,
                    crate::api::ColorGamut::DisplayP3,
                    Some(crate::backend::pipelines::GamutOutputEncoding::DisplayP3Linear),
                )
            } else {
                let fmt = match config.blend_space {
                    crate::backend::BlendSpace::Linear => wgpu::TextureFormat::Rgba8UnormSrgb,
                    crate::backend::BlendSpace::Srgb => wgpu::TextureFormat::Rgba8Unorm,
                };
                (
                    fmt,
                    fmt,
                    wgpu::SurfaceColorSpace::Auto,
                    crate::api::ColorGamut::Srgb,
                    None,
                )
            };

        let fit = allocate::fit_frame(width, height, allocate::max_texture_side(&device));
        let target = crate::backend::render_targets::RenderTarget::new(
            &device,
            fit.width,
            fit.height,
            surface_format,
            Some("Lumina Offscreen Surface"),
        )
        .map_err(CompositorError::from)?;

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            format: surface_format,
            width: fit.width,
            height: fit.height,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: if config.transparent {
                wgpu::CompositeAlphaMode::PreMultiplied
            } else {
                wgpu::CompositeAlphaMode::Opaque
            },
            view_formats: vec![],
            desired_maximum_frame_latency: super::MAX_FRAME_LATENCY,
            color_space,
        };

        let mut renderer = Self::assemble(
            instance,
            adapter,
            device,
            queue,
            RenderSurface::Offscreen { target },
            surface_config,
            render_format,
            active_color_gamut,
            #[cfg(feature = "hdr")]
            display,
            #[cfg(not(feature = "hdr"))]
            resolve_encoding,
            fit,
            (width, height),
            config,
            None,
            #[cfg(feature = "text")]
            None,
        )?;
        renderer.set_scale_factor(scale_factor);
        Ok(renderer)
    }

    /// Creates a renderer and window from window attributes.
    ///
    /// This is the recommended way to create a renderer for desktop applications.
    /// It creates the window invisibly, initialises the GPU and accessibility
    /// bridge, then shows the window — guaranteeing the correct initialisation
    /// order for AccessKit / VoiceOver. A window `attrs` asks to be hidden
    /// (`with_visible(false)`) stays hidden until the caller shows it.
    ///
    /// # Errors
    /// Returns an error if window creation or GPU initialization fails.
    pub async fn create_window(
        attrs: winit::window::WindowAttributes,
        event_loop: &winit::event_loop::ActiveEventLoop,
    ) -> Result<(Self, Arc<winit::window::Window>), RenderError> {
        Self::create_window_with_config(attrs, event_loop, RendererConfig::default()).await
    }

    /// Creates a window and renderer with custom configuration.
    ///
    /// Like [`create_window`](Self::create_window) but accepts a [`RendererConfig`]
    /// for customizing atlas sizes, presentation mode, and other options.
    pub async fn create_window_with_config(
        attrs: winit::window::WindowAttributes,
        event_loop: &winit::event_loop::ActiveEventLoop,
        config: RendererConfig,
    ) -> Result<(Self, Arc<winit::window::Window>), RenderError> {
        let _span = tracing::info_span!(
            "Renderer::create_window",
            presentation_mode = ?config.presentation_mode,
            enable_feedback = config.enable_feedback,
        )
        .entered();

        // Start portal preferences and system font discovery before GPU init so
        // both finish in parallel with Vulkan/Metal/DX12 device creation.
        let preference_source = crate::platform::preferences::PreferenceSource::start();
        #[cfg(all(feature = "text", not(target_arch = "wasm32")))]
        let font_thread = std::thread::Builder::new()
            .name("lumina-fonts".into())
            .spawn(crate::text::TextRenderer::new)
            .ok();

        // Initialize the GPU device before creating the OS window so the
        // Wayland xdg_toplevel does not sit unmapped for 100+ ms while the
        // driver initializes.
        let (mut instance, mut adapter) =
            Self::acquire_instance_and_adapter(Some(Box::new(event_loop.owned_display_handle())))
                .await?;
        let (mut device, mut queue) = Self::request_device(&adapter).await?;

        // The token is unconditional: it identifies this launch rather than
        // this application, and a caller has no way to supply one through
        // `attrs`. Any app id the caller already set is left alone.
        let attrs = crate::platform::winit::apply_desktop_identity(attrs, event_loop, None);
        // The title is taken here because it cannot be taken back from the
        // window: `Window::title()` is empty on X11 and Wayland.
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        let window_title = attrs.title.clone();
        let visible = attrs.visible;
        let window = Arc::new(event_loop.create_window(attrs.with_visible(false))?);
        #[cfg(target_os = "ios")]
        let _ = lumina_ios_platform::attach_to_window_scene(window.as_ref());

        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;
        let mut surface = instance.create_surface(Arc::clone(&window))?;

        // Rare multi-GPU fallback: if the device-first adapter cannot present
        // to this window surface, re-select a surface-compatible adapter (and
        // fall back to secondary backends when allowed).
        if !adapter.is_surface_supported(&surface) {
            adapter = match instance
                .request_adapter(&Self::high_perf_adapter_options(Some(&surface)))
                .await
            {
                Ok(adapter) => adapter,
                Err(_) if wgpu::Backends::from_env().is_none() => {
                    instance = super::secondary_instance(Some(Box::new(
                        event_loop.owned_display_handle(),
                    )));
                    surface = instance.create_surface(Arc::clone(&window))?;
                    instance
                        .request_adapter(&Self::high_perf_adapter_options(Some(&surface)))
                        .await
                        .map_err(|_| RenderError::AdapterRequest)?
                }
                Err(_) => return Err(RenderError::AdapterRequest),
            };
            (device, queue) = Self::request_device(&adapter).await?;
        }

        #[cfg(all(feature = "text", not(target_arch = "wasm32")))]
        let prebuilt_text_renderer = font_thread.and_then(|h| h.join().ok());
        #[cfg(all(feature = "text", target_arch = "wasm32"))]
        let prebuilt_text_renderer = None;

        let mut renderer = Self::configure_and_assemble(
            instance,
            adapter,
            device,
            queue,
            surface,
            size.width.max(1),
            size.height.max(1),
            config,
            Some(preference_source),
            #[cfg(feature = "text")]
            prebuilt_text_renderer,
        )?;
        renderer.set_scale_factor(scale_factor);

        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        let a11y_bridge = crate::a11y::AccessibilityBridge::new(event_loop, &window, window_title);

        if visible {
            window.set_visible(true);
            // On macOS, configuring a surface on an invisible window sets
            // drawableSize on the CAMetalLayer, which may not apply until the
            // view has a backing store. Elsewhere, skip the redundant
            // swapchain teardown when the size did not change.
            let visible_size = window.inner_size();
            if visible_size.width > 0
                && visible_size.height > 0
                && (cfg!(any(target_os = "macos", target_os = "ios"))
                    || (visible_size.width, visible_size.height) != (size.width, size.height))
            {
                renderer.resize(visible_size.width, visible_size.height);
            }
        }
        renderer.set_window(Arc::clone(&window));
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        renderer.attach_a11y_bridge(a11y_bridge);
        #[cfg(target_os = "android")]
        renderer.attach_android_app(event_loop);
        Ok((renderer, window))
    }

    /// Creates a new winit window and attaches its surface to this renderer,
    /// preserving the existing GPU device, compositor pipelines, glyph atlas,
    /// and texture caches.
    ///
    /// Mirrors [`create_window_with_config`](Self::create_window_with_config)'s
    /// initialization order (create hidden → attach surface → attach
    /// accessibility bridge → show and reconfigure → bind window hooks) for
    /// re-entrant `ApplicationHandler::resumed` after
    /// [`release_surface`](Self::release_surface).
    ///
    /// # Errors
    /// Returns an error if called on an offscreen renderer, window creation
    /// fails, or attaching the new surface fails.
    pub fn resume_window(
        &mut self,
        attrs: winit::window::WindowAttributes,
        event_loop: &winit::event_loop::ActiveEventLoop,
    ) -> Result<Arc<winit::window::Window>, RenderError> {
        if matches!(self.surface, RenderSurface::Offscreen { .. }) {
            return Err(RenderError::OffscreenSurface);
        }
        let attrs = crate::platform::winit::apply_desktop_identity(attrs, event_loop, None);
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        let window_title = attrs.title.clone();
        let visible = attrs.visible;
        let window = Arc::new(event_loop.create_window(attrs.with_visible(false))?);
        #[cfg(target_os = "ios")]
        let _ = lumina_ios_platform::attach_to_window_scene(window.as_ref());

        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;
        self.resume_surface(window.clone(), size.width.max(1), size.height.max(1))?;
        self.set_scale_factor(scale_factor);

        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        let a11y_bridge = crate::a11y::AccessibilityBridge::new(event_loop, &window, window_title);

        if visible {
            window.set_visible(true);
            let visible_size = window.inner_size();
            if visible_size.width > 0
                && visible_size.height > 0
                && (cfg!(any(target_os = "macos", target_os = "ios"))
                    || (visible_size.width, visible_size.height) != (size.width, size.height))
            {
                self.resize(visible_size.width, visible_size.height);
            }
        }
        self.set_window(Arc::clone(&window));
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        self.attach_a11y_bridge(a11y_bridge);
        #[cfg(target_os = "android")]
        self.attach_android_app(event_loop);
        Ok(window)
    }

    /// Creates a new renderer backed by a host-supplied
    /// [`PlatformBackend`](crate::backend::PlatformBackend) using default
    /// [`RendererConfig`].
    ///
    /// Calls [`PlatformBackend::create_surface`](crate::backend::PlatformBackend::create_surface)
    /// to obtain the [`wgpu::Surface`], configures the renderer to the
    /// backend's reported size and scale factor, and installs the backend as
    /// the active window driver for cursor, IME, resize, origin, and redraw
    /// requests.
    ///
    /// # Errors
    /// Returns an error if GPU initialization or surface creation fails.
    pub async fn with_platform_backend(
        backend: Box<dyn crate::backend::PlatformBackend>,
    ) -> Result<Self, RenderError> {
        Self::with_platform_backend_and_config(backend, RendererConfig::default()).await
    }

    /// Creates a new renderer backed by a host-supplied
    /// [`PlatformBackend`](crate::backend::PlatformBackend) with custom
    /// [`RendererConfig`].
    ///
    /// # Errors
    /// Returns an error if GPU initialization or surface creation fails.
    pub async fn with_platform_backend_and_config(
        backend: Box<dyn crate::backend::PlatformBackend>,
        config: RendererConfig,
    ) -> Result<Self, RenderError> {
        let (width, height) = backend.size();
        let width = width.max(1);
        let height = height.max(1);
        let preference_source = crate::platform::preferences::PreferenceSource::start();
        let (instance, mut adapter) = Self::acquire_instance_and_adapter(None).await?;

        let surface = backend.create_surface(&instance)?;
        if !adapter.is_surface_supported(&surface) {
            adapter = instance
                .request_adapter(&Self::high_perf_adapter_options(Some(&surface)))
                .await
                .map_err(|_| RenderError::AdapterRequest)?;
        }

        let (device, queue) = Self::request_device(&adapter).await?;
        let mut renderer = Self::configure_and_assemble(
            instance,
            adapter,
            device,
            queue,
            surface,
            width,
            height,
            config,
            Some(preference_source),
            #[cfg(feature = "text")]
            None,
        )?;
        renderer.set_platform_backend(backend);
        Ok(renderer)
    }

    /// Attaches a constructed desktop AccessKit bridge to the active `WinitDriver`.
    #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
    fn attach_a11y_bridge(&mut self, bridge: crate::a11y::AccessibilityBridge) {
        if let super::window_driver::WindowDriver::Winit(driver) = &mut self.window_driver {
            driver.a11y_bridge = Some(bridge);
        }
    }

    /// Creates a new renderer from an existing `Arc<Window>`.
    ///
    /// Prefer [`create_window`](Self::create_window) for new code — it handles
    /// window creation and accessibility setup in the correct order.
    ///
    /// When using this method with the `a11y` feature, the window **must** be
    /// created with `.with_visible(false)` so the AccessKit adapter can attach
    /// before the OS queries the accessibility tree.
    ///
    /// # Errors
    /// Returns an error if GPU initialization fails.
    // `event_loop` feeds the AccessKit adapter, gated inside.
    #[cfg_attr(
        any(not(feature = "a11y"), target_arch = "wasm32"),
        allow(unused_variables)
    )]
    pub async fn from_arc_window(
        window: Arc<winit::window::Window>,
        width: u32,
        height: u32,
        event_loop: &winit::event_loop::ActiveEventLoop,
    ) -> Result<Self, RenderError> {
        let scale_factor = window.scale_factor() as f32;
        let mut renderer = Self::new(window.clone(), width, height).await?;
        renderer.set_scale_factor(scale_factor);

        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        let a11y_bridge = if window.is_visible() != Some(true) {
            // A caller who built the window itself keeps its title; every
            // platform that can report one reports it here.
            let title = window.title();
            let bridge = crate::a11y::AccessibilityBridge::new(event_loop, &window, title);
            window.set_visible(true);
            Some(bridge)
        } else {
            tracing::warn!(
                "Window is already visible — AccessKit adapter not created. \
                 Create the window with .with_visible(false) to enable accessibility."
            );
            None
        };

        renderer.set_window(window);
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        if let Some(bridge) = a11y_bridge {
            renderer.attach_a11y_bridge(bridge);
        }
        #[cfg(target_os = "android")]
        renderer.attach_android_app(event_loop);
        Ok(renderer)
    }
}

/// Converts Android's physical `content_rect` (the unobstructed region of the
/// activity window) into logical [`SafeAreaInsets`](crate::api::SafeAreaInsets).
#[cfg(any(target_os = "android", test))]
pub(crate) fn android_content_rect_insets(
    width: u32,
    height: u32,
    scale: f32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> crate::api::SafeAreaInsets {
    if width == 0 || height == 0 || !scale.is_finite() || scale <= 0.0 {
        return crate::api::SafeAreaInsets::ZERO;
    }
    // An uninitialized NativeActivity content_rect is (0, 0, 0, 0); treat an
    // empty rect as unknown rather than claiming the entire screen is inset.
    if right <= left || bottom <= top {
        return crate::api::SafeAreaInsets::ZERO;
    }
    crate::api::SafeAreaInsets {
        top: top.max(0) as f32 / scale,
        right: (width as i32 - right).max(0) as f32 / scale,
        bottom: (height as i32 - bottom).max(0) as f32 / scale,
        left: left.max(0) as f32 / scale,
    }
}

#[cfg(test)]
mod surface_lifecycle_tests {
    use super::*;

    #[test]
    fn compatible_surface_format_prefers_exact_match() {
        let formats = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        ];
        let (surface_fmt, view_fmts) =
            select_compatible_surface_format(&formats, wgpu::TextureFormat::Bgra8UnormSrgb)
                .unwrap();
        assert_eq!(surface_fmt, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert!(view_fmts.is_empty());
    }

    #[test]
    fn compatible_surface_format_falls_back_to_unorm_with_srgb_view() {
        let formats = [wgpu::TextureFormat::Bgra8Unorm];
        let (surface_fmt, view_fmts) =
            select_compatible_surface_format(&formats, wgpu::TextureFormat::Bgra8UnormSrgb)
                .unwrap();
        assert_eq!(surface_fmt, wgpu::TextureFormat::Bgra8Unorm);
        assert_eq!(view_fmts, vec![wgpu::TextureFormat::Bgra8UnormSrgb]);
    }

    #[test]
    fn compatible_surface_format_falls_back_to_srgb_with_unorm_view() {
        let formats = [wgpu::TextureFormat::Rgba8UnormSrgb];
        let (surface_fmt, view_fmts) =
            select_compatible_surface_format(&formats, wgpu::TextureFormat::Rgba8Unorm).unwrap();
        assert_eq!(surface_fmt, wgpu::TextureFormat::Rgba8UnormSrgb);
        assert_eq!(view_fmts, vec![wgpu::TextureFormat::Rgba8Unorm]);
    }

    #[test]
    fn compatible_surface_format_rejects_mismatched_or_empty() {
        let err = select_compatible_surface_format(
            &[wgpu::TextureFormat::Rgba8UnormSrgb],
            wgpu::TextureFormat::Bgra8UnormSrgb,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            RenderError::IncompatibleSurfaceFormat {
                expected: wgpu::TextureFormat::Bgra8UnormSrgb
            }
        ));

        let empty_err =
            select_compatible_surface_format(&[], wgpu::TextureFormat::Bgra8UnormSrgb).unwrap_err();
        assert!(matches!(
            empty_err,
            RenderError::IncompatibleSurfaceFormat {
                expected: wgpu::TextureFormat::Bgra8UnormSrgb
            }
        ));
    }

    #[test]
    fn android_content_rect_insets_converts_physical_margins_to_logical() {
        // Pixel 9 Pro portrait: 960x2142 @ 3.0x, status bar 153px, gesture bar 54px.
        let insets = android_content_rect_insets(960, 2142, 3.0, 0, 153, 960, 2088);
        assert_eq!(insets.top, 51.0);
        assert_eq!(insets.bottom, 18.0);
        assert_eq!(insets.left, 0.0);
        assert_eq!(insets.right, 0.0);
    }

    #[test]
    fn android_content_rect_insets_ignores_empty_or_invalid_bounds() {
        assert_eq!(
            android_content_rect_insets(960, 2142, 3.0, 0, 0, 0, 0),
            crate::api::SafeAreaInsets::ZERO
        );
        assert_eq!(
            android_content_rect_insets(0, 2142, 3.0, 0, 153, 960, 2088),
            crate::api::SafeAreaInsets::ZERO
        );
        assert_eq!(
            android_content_rect_insets(960, 2142, 0.0, 0, 153, 960, 2088),
            crate::api::SafeAreaInsets::ZERO
        );
    }
}
