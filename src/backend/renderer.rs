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

use thiserror::Error;

use std::collections::HashMap;

use crate::CursorPosition;
use crate::api::Quad;
use crate::api::{ForeignComposite, ForeignTextureEntry, ForeignTextureError, ForeignTextureId};
use crate::backend::readback::TextureReadback;
use crate::backend::screenshot::{Screenshot, ScreenshotError};
use crate::backend::textures::TextureManager;
#[cfg(feature = "text")]
use crate::compositor::TextBuilder as CompositorTextBuilder;
use crate::compositor::{
    Compositor, CompositorBuilder, CompositorError, FeedbackConfig, OpaqueRegion,
};
use crate::layout::{InteractionContext, Rect};

/// Reason a surface texture acquisition failed.
///
/// Mirrors the failure variants of [`wgpu::Surface::get_current_texture`] so
/// applications can react to each case without matching on error strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceFailure {
    /// Acquisition timed out. Transient — skip the frame and try again.
    Timeout,
    /// The surface configuration no longer matches the underlying surface
    /// (e.g. after a resize). Reconfigure the surface and try again.
    Outdated,
    /// The surface has been lost and must be recreated before it can present
    /// again. If the device itself is lost, all GPU resources must be
    /// recreated.
    Lost,
    /// A validation error was raised inside acquisition. If this repeats every
    /// frame, the device is most likely lost (the surface will never recover
    /// on its own); run with `RUST_LOG=wgpu_hal=warn` to see the underlying
    /// cause.
    Validation,
}

impl std::fmt::Display for SurfaceFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => f.write_str("timeout"),
            Self::Outdated => f.write_str("outdated"),
            Self::Lost => f.write_str("surface lost"),
            Self::Validation => f.write_str(
                "validation error (if persistent, the device is likely lost; \
                 run with RUST_LOG=wgpu_hal=warn for the underlying cause)",
            ),
        }
    }
}

/// Errors that can occur during rendering.
#[derive(Debug, Error)]
pub enum RenderError {
    /// Failed to request GPU adapter
    #[error("failed to request GPU adapter")]
    AdapterRequest,
    /// Failed to request GPU device
    #[error("failed to request GPU device: {0}")]
    DeviceRequest(#[from] wgpu::RequestDeviceError),
    /// Surface texture acquisition failed
    #[error("surface texture acquisition failed: {0}")]
    SurfaceAcquire(SurfaceFailure),
    /// Surface is occluded (window not visible) — skip the frame, not a real error.
    ///
    /// Returned when the OS compositor reports the window is fully behind other
    /// windows. This is cross-platform: macOS, Wayland, and Windows can all
    /// report occlusion. The correct response is to stop rendering until the
    /// next redraw request.
    #[error("surface occluded (window not visible)")]
    SurfaceOccluded,
    /// Failed to create surface
    #[error("failed to create surface: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    /// Compositor error
    #[error("compositor error: {0}")]
    Compositor(#[from] CompositorError),
    /// Failed to create window
    #[error("failed to create window: {0}")]
    WindowCreation(#[from] winit::error::OsError),
}

/// Presentation mode for frame display.
///
/// Different modes trade off between latency, tearing, and frame pacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentationMode {
    /// VSync enabled - frames wait for display refresh (no tearing, higher latency).
    Vsync,
    /// Mailbox - latest frame presented at vsync, old frames discarded.
    /// No tearing, no queue blocking, lowest latency among vsync'd modes.
    ///
    /// Pair it with idle suppression for zero-power idle: drive the event
    /// loop through a [`FramePacer`](crate::FramePacer) so it sets
    /// `ControlFlow::Wait` (and stops rendering entirely while the window
    /// is hidden) whenever no frame is owed. The [`app_loop`](crate::app_loop)
    /// runner does this for you; hand-rolled loops call `pacer.decide()`.
    #[default]
    Mailbox,
    /// Immediate - uncapped framerate with possible tearing (lowest latency).
    Immediate,
    /// FIFO Relaxed - adaptive VSync that may tear if frames miss their deadline.
    FifoRelaxed,
}

impl PresentationMode {
    /// Converts to the corresponding wgpu PresentMode.
    ///
    /// Use this when you know the mode is supported. For automatic fallback
    /// to supported modes, use [`select_best`](Self::select_best) instead.
    pub fn to_wgpu(self) -> wgpu::PresentMode {
        match self {
            Self::Vsync => wgpu::PresentMode::AutoVsync,
            Self::Mailbox => wgpu::PresentMode::Mailbox,
            Self::Immediate => wgpu::PresentMode::Immediate,
            Self::FifoRelaxed => wgpu::PresentMode::FifoRelaxed,
        }
    }

    /// Selects the best available mode from the surface capabilities.
    ///
    /// If the requested mode is not supported, falls back to a similar mode:
    /// - `Mailbox` → `FifoRelaxed` → `Fifo`
    /// - `Immediate` → `Mailbox` → `Fifo`
    /// - `FifoRelaxed` → `Fifo`
    /// - `Vsync` → `Fifo`
    pub fn select_best(self, capabilities: &wgpu::SurfaceCapabilities) -> wgpu::PresentMode {
        let desired = self.to_wgpu();

        // Check if desired mode is available
        if capabilities.present_modes.contains(&desired) {
            return desired;
        }

        // Fallback chain based on preference
        match self {
            Self::Mailbox => {
                // Mailbox -> FifoRelaxed -> Fifo
                if capabilities
                    .present_modes
                    .contains(&wgpu::PresentMode::FifoRelaxed)
                {
                    wgpu::PresentMode::FifoRelaxed
                } else {
                    wgpu::PresentMode::Fifo
                }
            }
            Self::Immediate => {
                // Immediate -> Mailbox -> Fifo
                if capabilities
                    .present_modes
                    .contains(&wgpu::PresentMode::Mailbox)
                {
                    wgpu::PresentMode::Mailbox
                } else {
                    wgpu::PresentMode::Fifo
                }
            }
            Self::FifoRelaxed => {
                // FifoRelaxed -> Fifo
                wgpu::PresentMode::Fifo
            }
            Self::Vsync => wgpu::PresentMode::Fifo,
        }
    }
}

/// Configuration for creating a [`Renderer`].
///
/// All fields are optional and default to sensible values. Use this when you
/// need to customize atlas sizes or presentation mode.
///
/// # Example
///
/// ```ignore
/// let config = RendererConfig::default()
///     .with_glyph_atlas_max_size(8192);  // CJK app with many glyphs
///
/// let (renderer, window) = Renderer::create_window_with_config(attrs, event_loop, config).await?;
/// ```
#[derive(Debug, Clone, Default)]
pub struct RendererConfig {
    /// Presentation mode. Default: Mailbox.
    pub presentation_mode: PresentationMode,
    /// Whether to enable feedback effects (trails, tunnels, warp). Default: false.
    pub enable_feedback: bool,
    /// Initial glyph atlas size. Default: 1024 (auto-doubled on HiDPI).
    ///
    /// Only set this if you know your app has unusual text demands.
    pub glyph_atlas_size: Option<u32>,
    /// Maximum glyph atlas size for auto-growth. Default: 4096.
    ///
    /// Increase for apps with many font sizes or large character sets.
    pub glyph_atlas_max_size: Option<u32>,
    /// Maximum SDF atlas size for auto-growth. Default: 4096.
    pub sdf_atlas_max_size: Option<u32>,
    /// Backdrop blur regions the compositor can render per frame. Default: 8.
    ///
    /// Every glass panel, frosted sidebar, or vibrancy surface visible at once
    /// costs one region. Raise this for UIs that show many simultaneously —
    /// a card grid where each card blurs its backdrop, for instance. Regions
    /// past the budget still render, they just lose their blur.
    pub max_backdrop_regions: Option<usize>,
    /// The color space alpha blending and compositing run in.
    /// Default: [`BlendSpace`](crate::backend::BlendSpace)`::Linear`
    /// (physically correct light mixing).
    ///
    /// `BlendSpace::Srgb` blends gamma-encoded values the way browsers
    /// composite SDR content — use it for pixel parity with verbatim CSS
    /// ports. SDR only: the HDR feature path is linear by definition and
    /// ignores this with a warning.
    pub blend_space: crate::backend::BlendSpace,
}

impl RendererConfig {
    /// Sets the maximum glyph atlas size for auto-growth.
    #[must_use]
    pub fn with_glyph_atlas_max_size(mut self, max_size: u32) -> Self {
        self.glyph_atlas_max_size = Some(max_size);
        self
    }

    /// Sets the maximum SDF atlas size for auto-growth.
    #[must_use]
    pub fn with_sdf_atlas_max_size(mut self, max_size: u32) -> Self {
        self.sdf_atlas_max_size = Some(max_size);
        self
    }

    /// Sets the initial glyph atlas size.
    #[must_use]
    pub fn with_glyph_atlas_size(mut self, size: u32) -> Self {
        self.glyph_atlas_size = Some(size);
        self
    }

    /// Sets how many backdrop blur regions can render per frame.
    ///
    /// Clamped to `1..=`[`MAX_REGIONS_LIMIT`](crate::compositor::MAX_REGIONS_LIMIT) (16).
    /// See [`RendererConfig::max_backdrop_regions`].
    #[must_use]
    pub fn with_max_backdrop_regions(mut self, max_regions: usize) -> Self {
        self.max_backdrop_regions = Some(crate::compositor::clamp_max_regions(max_regions));
        self
    }

    /// Enables feedback effects.
    #[must_use]
    pub fn with_feedback(mut self) -> Self {
        self.enable_feedback = true;
        self
    }

    /// Sets the presentation mode.
    #[must_use]
    pub fn with_presentation_mode(mut self, mode: PresentationMode) -> Self {
        self.presentation_mode = mode;
        self
    }

    /// Sets the blend space (see [`RendererConfig::blend_space`]).
    #[must_use]
    pub fn with_blend_space(mut self, space: crate::backend::BlendSpace) -> Self {
        self.blend_space = space;
        self
    }

    /// Configures rendering so verbatim CSS colors match browser output.
    ///
    /// One call: compositing switches to gamma-encoded sRGB
    /// ([`BlendSpace::Srgb`](crate::backend::BlendSpace::Srgb)), and
    /// everything downstream follows by derivation — filters run on encoded
    /// values (as browsers run CSS filters) and simple gradients without an
    /// explicit [`ColorSpace`](crate::ColorSpace) interpolate in `in srgb`
    /// (the CSS default). Explicitly authored gradient spaces are respected.
    ///
    /// Lumina's default stays linear light — physically correct and
    /// HDR-consistent. Use this preset when recreating CSS designs whose
    /// colors were tuned against browser compositing:
    /// `rgba(0,65,184,.625)` over white renders the browser's `(96,136,211)`
    /// under this preset instead of linear light's `(168,174,215)`.
    #[must_use]
    pub fn css_compat_colors(self) -> Self {
        self.with_blend_space(crate::backend::BlendSpace::Srgb)
    }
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
    surface: wgpu::Surface<'window>,
    surface_config: wgpu::SurfaceConfiguration,
    surface_caps: wgpu::SurfaceCapabilities,
    /// Format used for render pass views (sRGB for SDR, Rgba16Float/Rgb10a2Unorm for HDR).
    render_format: wgpu::TextureFormat,

    /// The display the tonemap pass encodes for: the negotiated surface's
    /// encoding and where the OS puts SDR white.
    #[cfg(feature = "hdr")]
    display: crate::api::DisplayTarget,

    // Delegate all rendering to Compositor
    compositor: Compositor,

    // Texture management
    textures: TextureManager,

    // Renderer-specific state
    presentation_mode: PresentationMode,
    scale_factor: f32,

    // Late-latching cursor position for cursor-relative effects
    cursor: CursorPosition,

    // Interaction state for ViewTrees (hover, focus, pressed, animations).
    // Managed internally by Renderer - users don't need to worry about it.
    interaction_state: InteractionContext,

    // The design tokens views resolve against; its motion profile is the
    // transition for interactive views that don't set their own.
    design_tokens: crate::DesignTokens,

    // Text measurer for ViewTree layout in builds without the `text` feature,
    // installed via `set_text_measurer`. Text builds measure with the
    // compositor's internal text renderer instead.
    #[cfg(not(feature = "text"))]
    text_measurer: Option<Box<dyn crate::layout::TextMeasurer>>,

    // Current system color scheme (light/dark), updated on ThemeChanged events.
    color_scheme: crate::platform::ColorScheme,

    // Window reference for automatic platform output (cursor, IME).
    // Set by `from_arc_window`; None for raw surface targets.
    window: Option<Arc<winit::window::Window>>,

    // A screenshot was requested and the next presented frame should copy
    // itself out of the swapchain (see `request_screenshot`).
    screenshot_pending: bool,

    // The result of the most recent capture, held until `take_screenshot`.
    screenshot_result: Option<Result<Screenshot, ScreenshotError>>,

    // Edge detection for platform output application (cursor, IME state,
    // IME cursor area) so unchanged state doesn't spam window-system calls.
    platform_state: crate::platform::winit::WinitState,

    // Web text-input driver (hidden input beside the canvas). Created in
    // `set_window`; drained and edge-driven from `dispatch_event`.
    #[cfg(target_arch = "wasm32")]
    web_ime: Option<crate::web::WebIme>,

    // Last IME-allowed state applied to the web driver, for edge detection.
    #[cfg(target_arch = "wasm32")]
    web_ime_allowed: bool,

    // Web accessibility bridge (ARIA elements laid over the canvas). Created
    // in `set_window`; drained and published from `sync_accessibility`, as
    // the desktop bridge is.
    #[cfg(target_arch = "wasm32")]
    web_a11y: Option<crate::a11y::WebAccessibilityBridge>,

    // Keyboard-occlusion tracking via visualViewport (None where the API is
    // unsupported; insets read as zero).
    #[cfg(target_arch = "wasm32")]
    web_viewport: Option<crate::web::VisualViewportWatcher>,

    // On-demand font fallback (opt-in via `enable_font_fallback_with`).
    // Fetches font slices for codepoints that shape to `.notdef`; arrivals
    // are applied at frame start, missing coverage reported at frame end.
    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    font_fallback: Option<crate::web::WebFontFallback>,

    // Accessibility bridge for delivering the view tree to the OS (desktop only;
    // `web_a11y` is its counterpart in the browser).
    // Created automatically when using `from_arc_window` with an invisible window.
    #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
    a11y_bridge: Option<crate::a11y::AccessibilityBridge>,

    /// HDR intermediate render target (Rgba16Float).
    /// All compositor rendering goes here, then tone mapping writes to the swapchain.
    #[cfg(feature = "hdr")]
    hdr_intermediate: crate::backend::render_targets::RenderTarget,

    /// Bloom and tone mapping from the intermediate to the swapchain, with
    /// the HDR and bloom configuration that drives them.
    #[cfg(feature = "hdr")]
    hdr_resolve: crate::backend::HdrResolve,

    // === Foreign Texture Compositing ===
    /// Registered foreign textures keyed by their unique ID.
    foreign_textures: HashMap<ForeignTextureId, ForeignTextureEntry>,

    /// Next foreign texture ID to assign.
    next_foreign_id: u32,

    /// Pre-render callbacks invoked before each frame.
    /// Foreign renderers use these to encode GPU commands that produce the
    /// content Lumina will composite.
    pre_render_callbacks:
        Vec<Box<dyn FnMut(&wgpu::Device, &wgpu::Queue) -> Option<wgpu::CommandBuffer>>>,

    /// Overlay content a developer tool pushed for the next frame, drained by
    /// [`Frame::present`]. The pulled counterpart is
    /// [`Frame::overlay_quads`]; this exists because a tool outside the app —
    /// the [`AppLoop`](crate::app_loop::AppLoop) inspector — has no access to
    /// the frame chain the app owns through `present()`.
    #[cfg(feature = "devtools")]
    devtools_overlay: Option<DevtoolsOverlay>,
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

/// Maximum number of quad instances that can be rendered in a single draw call.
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

/// Each overlay layer's pose this frame, in layer order. A layer opened from
/// another ([`OverlayLayer::parent`](crate::layout::OverlayLayer::parent))
/// rides its parent's pose on top of its own, so a dropdown fades and slides
/// with the modal that opened it. Parents precede their children in the
/// layer list, so a parent's pose is final by the time its child composes
/// with it.
fn overlay_poses(
    tree: &crate::layout::ViewTree,
    viewport_w: f32,
    viewport_h: f32,
    z_step: f32,
) -> Vec<crate::layout::LayerTransform> {
    use crate::layout::LayerTransform;
    let layers: Vec<&crate::layout::OverlayLayer> = tree.overlays().collect();
    let mut poses: Vec<LayerTransform> = Vec::with_capacity(layers.len());
    for (i, overlay) in layers.iter().enumerate() {
        let transition = overlay.current_transition();
        let (opacity, scale, offset_x, offset_y) =
            transition.interpolate(overlay.animation_progress);
        let bounds = overlay
            .tree
            .cached_bounds()
            .unwrap_or(crate::layout::Rect::new(0.0, 0.0, viewport_w, viewport_h));
        let own = LayerTransform {
            scale: LayerTransform::uniform_scale(scale),
            anchor: [
                bounds.x + bounds.width * transition.scale_anchor[0],
                bounds.y + bounds.height * transition.scale_anchor[1],
            ],
            offset: [offset_x, offset_y],
            opacity,
            z_offset: z_step * (i + 1) as f32 + 1.0,
        };
        let parent = overlay
            .parent
            .as_deref()
            .and_then(|p| layers.iter().position(|l| l.key == p))
            .filter(|&pi| pi < i);
        poses.push(match parent {
            Some(pi) => own.within(&poses[pi]),
            None => own,
        });
    }
    poses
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
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());

        let surface = instance.create_surface(window)?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|_| RenderError::AdapterRequest)?;

        // Request GPU features. When gpu-profiler is enabled, request the
        // timestamp features we actually use. We use encoder-level queries
        // (write_timestamp on CommandEncoder), NOT pass-level timestamps.
        // Requesting TIMESTAMP_QUERY_INSIDE_PASSES can change how Metal
        // configures render pass descriptors, causing visual artifacts.
        #[allow(unused_mut)]
        let mut required_features = wgpu::Features::empty();
        #[cfg(feature = "gpu-profiler")]
        {
            let needed =
                wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
            let available = adapter.features() & needed;
            required_features |= available;
        }

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Lumina Device"),
                required_features,
                required_limits: super::device_limits(&adapter),
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::Off,
            })
            .await?;

        // Wrap in Arc for sharing with Compositor (needed for text rendering, etc.)
        let device = std::sync::Arc::new(device);
        let queue = std::sync::Arc::new(queue);

        // Configure the surface
        let surface_caps = surface.get_capabilities(&adapter);

        // When HDR is enabled, negotiate the best HDR-capable surface format.
        // Falls back to sRGB if no HDR format is available.
        #[cfg(feature = "hdr")]
        let negotiation = {
            if !config.blend_space.is_linear() {
                tracing::warn!(
                    "BlendSpace::Srgb is SDR-only; the HDR surface path blends \
                     linearly by definition — falling back to BlendSpace::Linear"
                );
            }
            let negotiation = crate::backend::render_targets::negotiate_hdr_surface(&surface_caps);
            tracing::info!(
                surface_format = ?negotiation.surface_format,
                color_space = ?negotiation.color_space,
                encoding = ?negotiation.encoding,
                "HDR surface negotiation"
            );
            negotiation
        };
        #[cfg(feature = "hdr")]
        let (surface_format, render_format) =
            (negotiation.surface_format, negotiation.render_format);
        #[cfg(feature = "hdr")]
        let display = display_target(&surface, &adapter, negotiation.encoding);

        #[cfg(not(feature = "hdr"))]
        let surface_format = surface_caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(surface_caps.formats[0]);

        // The render format decides the blend space (BlendSpace::of_format is
        // the single source of truth downstream):
        // - Linear: render through an sRGB view — on native the surface is
        //   typically already sRGB (e.g. Bgra8UnormSrgb); on web WebGPU only
        //   offers non-sRGB formats, so the sRGB variant is added as a view
        //   format. Hardware decodes/encodes around every blend.
        // - Srgb: render through the raw UNORM view, so blending runs on the
        //   stored gamma-encoded bytes, the way browsers composite SDR.
        // When HDR: render_format is already set by negotiate_hdr_surface.
        #[cfg(not(feature = "hdr"))]
        let render_format = match config.blend_space {
            crate::backend::BlendSpace::Linear => surface_format.add_srgb_suffix(),
            crate::backend::BlendSpace::Srgb => surface_format.remove_srgb_suffix(),
        };

        // Select the best available present mode
        let actual_present_mode = presentation_mode.select_best(&surface_caps);

        // COPY_SRC lets `request_screenshot` read the presented frame back.
        // It is free where offered (every desktop backend and WebGPU) and
        // simply absent otherwise, in which case screenshots report
        // `ScreenshotError::Unsupported` rather than failing configuration.
        let surface_usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | (surface_caps.usages & wgpu::TextureUsages::COPY_SRC);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: surface_usage,
            format: surface_format,
            width,
            height,
            present_mode: actual_present_mode,
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: if render_format != surface_format {
                vec![render_format]
            } else {
                vec![]
            },
            desired_maximum_frame_latency: 2,
            #[cfg(feature = "hdr")]
            color_space: negotiation.color_space,
            #[cfg(not(feature = "hdr"))]
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &surface_config);

        // Create Compositor with text support enabled by default (if text feature is available)
        let mut builder = CompositorBuilder::new()
            .size(width, height)
            .scale(1.0) // Will be updated via set_scale_factor()
            .buffer_capacity(INITIAL_INSTANCE_CAPACITY);

        #[cfg(feature = "text")]
        {
            builder = builder.with_text(); // Renderer always has text support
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

        // When HDR is enabled, the compositor uses Rgba16Float for all internal
        // rendering. A final blit copies the HDR intermediate to the swapchain.
        let compositor_fmt = crate::backend::render_targets::compositor_format(render_format);
        let mut compositor = builder.build(device.clone(), queue.clone(), compositor_fmt)?;

        // Enable automatic occlusion culling by default
        // This automatically skips rendering quads that are fully hidden behind opaque quads
        compositor.enable_occlusion_culling();

        let textures = TextureManager::new(&device);

        // HDR: create Rgba16Float intermediate target and tone mapping pipeline.
        #[cfg(feature = "hdr")]
        let hdr_intermediate = crate::backend::render_targets::RenderTarget::new(
            &device,
            width,
            height,
            wgpu::TextureFormat::Rgba16Float,
            Some("Lumina HDR Intermediate"),
        );
        #[cfg(feature = "hdr")]
        let hdr_config = if display.is_hdr() {
            // HDR swapchain detected — default to Passthrough so HDR values
            // reach the display. The user can switch to ACES/Reinhard if desired.
            crate::api::HdrConfig {
                operator: crate::api::ToneMapOperator::Passthrough,
                ..Default::default()
            }
        } else {
            crate::api::HdrConfig::default()
        };
        #[cfg(feature = "hdr")]
        let hdr_resolve =
            crate::backend::HdrResolve::new(&device, render_format, display, hdr_config);

        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            surface,
            surface_config,
            surface_caps,
            render_format,
            #[cfg(feature = "hdr")]
            display,
            compositor,
            textures,
            presentation_mode,
            scale_factor: 1.0,
            cursor: CursorPosition::new(),
            interaction_state: InteractionContext::new(),
            design_tokens: crate::DesignTokens::default(),
            #[cfg(not(feature = "text"))]
            text_measurer: None,
            color_scheme: crate::platform::ColorScheme::detect(),
            window: None,
            screenshot_pending: false,
            screenshot_result: None,
            platform_state: crate::platform::winit::WinitState::new(),
            #[cfg(target_arch = "wasm32")]
            web_ime: None,
            #[cfg(all(target_arch = "wasm32", feature = "text"))]
            font_fallback: None,
            #[cfg(target_arch = "wasm32")]
            web_ime_allowed: false,
            #[cfg(target_arch = "wasm32")]
            web_a11y: None,
            #[cfg(target_arch = "wasm32")]
            web_viewport: None,
            #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
            a11y_bridge: None,
            #[cfg(feature = "hdr")]
            hdr_intermediate,
            #[cfg(feature = "hdr")]
            hdr_resolve,
            foreign_textures: HashMap::new(),
            next_foreign_id: 1,
            pre_render_callbacks: Vec::new(),
            #[cfg(feature = "devtools")]
            devtools_overlay: None,
        })
    }

    /// Sets the window reference for cursor/IME feedback in `dispatch_event`.
    ///
    /// This is set automatically by [`create_window`](Renderer::create_window) and
    /// [`from_arc_window`](Renderer::from_arc_window). Only needed when using
    /// [`Renderer::new`] directly (e.g., on WASM where you create the window separately).
    pub fn set_window(&mut self, window: Arc<winit::window::Window>) {
        // A landed image decode has to ask for the frame that shows it.
        // Web has no worker threads to decode on and no `Send` window to
        // wake from one, so there it stays inline.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let wake = Arc::clone(&window);
            self.textures
                .set_redraw_waker(Arc::new(move || wake.request_redraw()));
        }
        self.window = Some(window);
        #[cfg(target_arch = "wasm32")]
        {
            self.init_web_ime();
            self.init_web_a11y();
        }
        // Font fallback may have been enabled before the window existed
        // (setup callbacks often run first) — its wake-on-arrival hook
        // needs the window, so (re)install it now.
        #[cfg(all(target_arch = "wasm32", feature = "text"))]
        self.install_font_fallback_redraw_hook();
    }

    /// Creates the web accessibility bridge for the window's canvas.
    ///
    /// Idempotent; skips silently when the window has no canvas. Failures
    /// are logged rather than propagated — an app a screen reader cannot
    /// read should still render.
    #[cfg(target_arch = "wasm32")]
    fn init_web_a11y(&mut self) {
        use winit::platform::web::WindowExtWebSys;

        if self.web_a11y.is_some() {
            return;
        }
        let Some(window) = &self.window else {
            return;
        };
        let Some(canvas) = window.canvas() else {
            tracing::warn!("window has no canvas; web accessibility unavailable");
            return;
        };
        match crate::a11y::WebAccessibilityBridge::for_canvas(&canvas) {
            Ok(bridge) => {
                // A screen reader's request arrives outside winit's event
                // stream; waking the loop gets it performed by the next frame.
                let wake = Arc::clone(window);
                bridge.set_redraw_hook(move || wake.request_redraw());
                self.web_a11y = Some(bridge);
            }
            Err(error) => {
                tracing::warn!(%error, "web accessibility bridge failed to initialize");
            }
        }
    }

    /// Creates the web text-input driver for the window's canvas.
    ///
    /// Idempotent; skips silently when the window has no canvas (offscreen
    /// targets). Failures are logged rather than propagated — an app without
    /// text input should still render.
    #[cfg(target_arch = "wasm32")]
    fn init_web_ime(&mut self) {
        use winit::platform::web::WindowExtWebSys;

        if self.web_ime.is_some() {
            return;
        }
        let Some(window) = &self.window else {
            return;
        };
        let Some(canvas) = window.canvas() else {
            tracing::warn!("window has no canvas; web text input unavailable");
            return;
        };
        match crate::web::WebIme::new(&canvas) {
            Ok(ime) => {
                // Composition events arrive outside winit's event stream;
                // waking the loop gets them drained by `dispatch_event`.
                let wake = Arc::clone(window);
                ime.set_redraw_hook(move || wake.request_redraw());
                self.web_ime = Some(ime);
            }
            Err(error) => {
                tracing::warn!(%error, "web text-input driver failed to initialize");
            }
        }

        let wake = Arc::clone(window);
        self.web_viewport = crate::web::VisualViewportWatcher::new(move || wake.request_redraw());
    }

    /// Window regions obscured by platform UI, in logical pixels.
    ///
    /// On web this tracks the on-screen keyboard through `visualViewport`
    /// (see [`web::viewport`](crate::web::viewport)); runners use it to
    /// scroll focused content out of the obscured region. Zero on desktop
    /// targets — nothing overlays the window there.
    pub fn safe_area_insets(&self) -> crate::api::SafeAreaInsets {
        #[cfg(target_arch = "wasm32")]
        {
            self.web_viewport
                .as_ref()
                .map(|w| w.insets())
                .unwrap_or(crate::api::SafeAreaInsets::ZERO)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::api::SafeAreaInsets::ZERO
        }
    }

    /// Returns the window's content origin in screen coordinates plus size and scale.
    ///
    /// Returns `(content_x, content_y, width, height, scale_factor)` where the
    /// position is the top-left of the content area (below the title bar) in
    /// physical screen coordinates. Returns `None` if no window is set.
    pub fn window_content_origin(&self) -> Option<(i32, i32, u32, u32, f64)> {
        let window = self.window.as_ref()?;
        let pos = window.inner_position().ok()?;
        let size = window.inner_size();
        let scale = window.scale_factor();
        Some((pos.x, pos.y, size.width, size.height, scale))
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
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// Returns the screenshot produced since the last call, if any.
    ///
    /// `Some(Err(..))` means a request was made but the frame could not be
    /// read back — the surface has no `COPY_SRC` usage, its format is one
    /// readback does not understand, or the GPU copy failed. HDR surfaces
    /// are read back clamped to SDR; see [`Screenshot`].
    pub fn take_screenshot(&mut self) -> Option<Result<Screenshot, ScreenshotError>> {
        self.screenshot_result.take()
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
        self.surface_config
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
        );
        readback.copy_texture_to_buffer(encoder, surface_texture);
        Ok(readback)
    }

    /// Waits for the copy recorded by `begin_screenshot` and converts it to
    /// straight RGBA8. Blocks on the GPU — acceptable for a diagnostic
    /// capture, never on a hot path.
    fn finish_screenshot(&self, readback: TextureReadback) -> Result<Screenshot, ScreenshotError> {
        let encoding = self.surface_encoding()?;
        let opaque = self.surface_config.alpha_mode == wgpu::CompositeAlphaMode::Opaque;
        let pixels = readback.read_pixels_blocking(&self.device)?;
        let (width, height) = readback.dimensions();
        Ok(Screenshot {
            width,
            height,
            rgba: crate::backend::screenshot::to_rgba8(&pixels, encoding, opaque),
        })
    }

    /// Requests a new window content size in logical pixels.
    ///
    /// This is a request to the windowing system, not a guarantee: the
    /// window manager may clamp the size (minimum size, display bounds)
    /// or apply it asynchronously. When the size actually changes, the
    /// resulting `WindowEvent::Resized` flows through the app's normal
    /// resize path. Query [`window_content_origin`](Self::window_content_origin)
    /// afterwards for the size that actually took effect.
    ///
    /// Returns `false` if no window is set or the requested size is not
    /// finite and positive.
    pub fn request_inner_size(&self, width: f32, height: f32) -> bool {
        let Some(window) = self.window.as_ref() else {
            return false;
        };
        if !width.is_finite() || !height.is_finite() || width < 1.0 || height < 1.0 {
            return false;
        }
        let _ = window.request_inner_size(winit::dpi::LogicalSize::new(width, height));
        true
    }

    /// Resizes the rendering surface.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            tracing::info!(width, height, "Renderer resized");
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
            self.compositor.resize(&self.device, width, height);

            // Recreate HDR intermediate at new size
            #[cfg(feature = "hdr")]
            {
                self.hdr_intermediate = crate::backend::render_targets::RenderTarget::new(
                    &self.device,
                    width,
                    height,
                    wgpu::TextureFormat::Rgba16Float,
                    Some("Lumina HDR Intermediate"),
                );
            }
        }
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

    /// Returns the active surface format.
    ///
    /// This is the format of the swapchain texture. Common values:
    /// - `Bgra8UnormSrgb` — standard SDR
    /// - `Rgba16Float` — HDR as scRGB (macOS EDR, Windows scRGB)
    /// - `Rgb10a2Unorm` — HDR10, PQ-encoded by the tonemap pass
    #[cfg(feature = "hdr")]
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
        self.surface
            .display_hdr_info(&self.adapter)
            .luminance
            .and_then(|luminance| luminance.max_nits)
            .filter(|nits| nits.is_finite() && *nits > 0.0)
            .unwrap_or(400.0)
    }

    /// Returns the current logical size (in logical pixels).
    ///
    /// This is what you should use for layout calculations. Lumina handles
    /// HiDPI scaling automatically.
    #[inline]
    pub fn size(&self) -> (f32, f32) {
        self.compositor.logical_size()
    }

    /// Returns the physical surface dimensions (in physical pixels).
    ///
    /// Most users should use [`size()`](Self::size) instead, which returns
    /// logical pixels for layout.
    #[inline]
    pub fn physical_size(&self) -> (u32, u32) {
        (self.surface_config.width, self.surface_config.height)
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

    // === Foreign Texture Compositing ===

    /// Returns the renderer's active render target format.
    ///
    /// Foreign textures must be created in this format. The format is
    /// `Bgra8UnormSrgb` for SDR rendering and `Rgba16Float` for HDR.
    #[inline]
    pub fn render_target_format(&self) -> wgpu::TextureFormat {
        self.render_format
    }

    /// Registers an externally-created texture for compositing.
    ///
    /// The texture must be created on the same `wgpu::Device` as this renderer
    /// and its format must match [`render_target_format()`](Self::render_target_format).
    /// The application is responsible for rendering content to it before each frame.
    ///
    /// # Errors
    ///
    /// Returns [`ForeignTextureError::FormatMismatch`] if the texture format
    /// doesn't match the renderer's render target format.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let device = renderer.device_arc();
    /// let format = renderer.render_target_format();
    ///
    /// let texture = device.create_texture(&wgpu::TextureDescriptor {
    ///     size: wgpu::Extent3d { width: 1280, height: 720, depth_or_array_layers: 1 },
    ///     format,
    ///     usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    ///     // ...
    /// });
    /// let view = Arc::new(texture.create_view(&Default::default()));
    ///
    /// let id = renderer.register_foreign_texture(view, (1280, 720), format)?;
    /// ```
    pub fn register_foreign_texture(
        &mut self,
        view: Arc<wgpu::TextureView>,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Result<ForeignTextureId, ForeignTextureError> {
        if format != self.render_format {
            return Err(ForeignTextureError::FormatMismatch {
                expected: self.render_format,
                got: format,
            });
        }

        let id = ForeignTextureId(self.next_foreign_id);
        self.next_foreign_id += 1;

        self.foreign_textures.insert(
            id,
            ForeignTextureEntry {
                view,
                size,
                format,
                dest_rect: None,
                opacity: 1.0,
                z_index: 0.0,
            },
        );

        Ok(id)
    }

    /// Updates a registered foreign texture's view and size.
    ///
    /// Call this after the foreign renderer recreates its texture (e.g., on
    /// resize or format change).
    ///
    /// # Errors
    ///
    /// Returns [`ForeignTextureError::NotFound`] if the ID is not registered,
    /// or [`ForeignTextureError::FormatMismatch`] if the new format doesn't match.
    pub fn update_foreign_texture(
        &mut self,
        id: ForeignTextureId,
        view: Arc<wgpu::TextureView>,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Result<(), ForeignTextureError> {
        if format != self.render_format {
            return Err(ForeignTextureError::FormatMismatch {
                expected: self.render_format,
                got: format,
            });
        }

        let entry = self
            .foreign_textures
            .get_mut(&id)
            .ok_or(ForeignTextureError::NotFound { id })?;

        entry.view = view;
        entry.size = size;
        entry.format = format;

        Ok(())
    }

    /// Removes a foreign texture registration.
    ///
    /// After this call, the ID is invalid and any views referencing it will
    /// render without the foreign texture.
    pub fn unregister_foreign_texture(&mut self, id: ForeignTextureId) {
        self.foreign_textures.remove(&id);
    }

    /// Sets the screen-space destination rectangle for a foreign texture.
    ///
    /// This is typically called by the layout system when a View with a
    /// `foreign_texture_id` is laid out. The dest_rect is in logical pixels:
    /// `[x, y, width, height]`.
    pub fn set_foreign_texture_dest(
        &mut self,
        id: ForeignTextureId,
        dest_rect: [f32; 4],
        opacity: f32,
        z_index: f32,
    ) {
        if let Some(entry) = self.foreign_textures.get_mut(&id) {
            entry.dest_rect = Some(dest_rect);
            entry.opacity = opacity;
            entry.z_index = z_index;
        }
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
    /// Inside a frame chain, prefer [`Frame::overlay_quads`].
    ///
    /// The quads carry their own [`RenderLayer`](crate::api::quad::RenderLayer),
    /// so an overlay-layer quad composites above the app's content regardless
    /// of z.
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

    /// Collects foreign textures that have viewport bounds for compositing.
    fn collect_foreign_composites(&self) -> Vec<ForeignComposite> {
        self.foreign_textures
            .values()
            .filter_map(|entry| {
                entry.dest_rect.map(|dest_rect| ForeignComposite {
                    view: entry.view.clone(),
                    dest_rect,
                    opacity: entry.opacity,
                    z_index: entry.z_index,
                })
            })
            .collect()
    }

    /// Returns the current surface configuration.
    #[inline]
    pub fn surface_config(&self) -> &wgpu::SurfaceConfiguration {
        &self.surface_config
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

    /// Sets the presentation mode.
    ///
    /// Use `PresentationMode::Mailbox` for high-refresh displays to achieve
    /// the lowest latency without tearing. Falls back to the best available
    /// mode if the requested mode isn't supported.
    pub fn set_presentation_mode(&mut self, mode: PresentationMode) {
        self.presentation_mode = mode;
        self.surface_config.present_mode = mode.select_best(&self.surface_caps);
        self.surface.configure(&self.device, &self.surface_config);
    }

    /// Returns the available presentation modes for this surface.
    pub fn available_present_modes(&self) -> &[wgpu::PresentMode] {
        &self.surface_caps.present_modes
    }

    /// Returns true if the specified presentation mode is available.
    pub fn is_present_mode_available(&self, mode: PresentationMode) -> bool {
        self.surface_caps.present_modes.contains(&mode.to_wgpu())
    }

    /// Returns a reference to the GPU adapter.
    #[inline]
    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    /// Returns the current HiDPI scale factor.
    #[inline]
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Returns the current system color scheme (light or dark).
    ///
    /// Initialized from [`ColorScheme::detect()`] at creation time and
    /// updated automatically when `WindowEvent::ThemeChanged` is handled.
    #[inline]
    pub fn color_scheme(&self) -> crate::platform::ColorScheme {
        self.color_scheme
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
        self.compositor.set_scale_factor(scale);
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

    /// Handles common window events that affect rendering.
    ///
    /// This method automatically handles:
    /// - `WindowEvent::Resized` - resizes the surface
    /// - `WindowEvent::ScaleFactorChanged` - updates the scale factor
    /// - `WindowEvent::CursorMoved` - updates cursor position for late-latching
    ///
    /// Returns `true` if the event was handled, `false` otherwise.
    ///
    /// # Example
    ///
    /// ```ignore
    /// fn window_event(&mut self, event: WindowEvent) {
    ///     // Let renderer handle resize/scale factor/cursor automatically
    ///     renderer.handle_window_event(&event);
    ///
    ///     match event {
    ///         // Handle other events...
    ///     }
    /// }
    /// ```
    pub fn handle_window_event(&mut self, event: &winit::event::WindowEvent) -> bool {
        match event {
            winit::event::WindowEvent::Resized(size) => {
                self.resize(size.width, size.height);
                true
            }
            winit::event::WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.set_scale_factor(*scale_factor as f32);
                true
            }
            winit::event::WindowEvent::CursorMoved { position, .. } => {
                // Convert physical to logical and update late-latching cursor
                let (x, y) = self.to_logical(position.x as f32, position.y as f32);
                self.cursor.update(x, y);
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
                self.color_scheme = crate::platform::ColorScheme::from_winit(*theme);
                true
            }
            _ => false,
        }
    }

    /// Dispatches a winit event to both the Renderer and a ViewTree in one call.
    ///
    /// This handles everything an application needs for input:
    /// 1. Renderer concerns (resize, scale factor, cursor late-latching)
    /// 2. ViewTree input dispatch (pointer, keyboard, IME → focused view)
    /// 3. Platform output (cursor style, IME state) applied to the window
    ///
    /// Requires the Renderer to have been created with [`from_arc_window`](Self::from_arc_window).
    ///
    /// Returns whether the tree consumed the event (see
    /// [`EventResponse`](crate::layout::EventResponse)) — a focused view,
    /// overlay, or engine interaction took it. App-level fallbacks that
    /// share a trigger with tree behavior (an Escape shortcut, system back)
    /// should stand down when this is `true`.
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
        // Forward to accessibility adapter FIRST (per AccessKit docs)
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        if let (Some(bridge), Some(window)) = (&mut self.a11y_bridge, &self.window) {
            bridge.process_event(window, event);
        }

        // Deliver text input queued by the web driver before this event, so
        // ordering between committed text and subsequent keystrokes holds.
        #[cfg(target_arch = "wasm32")]
        self.pump_web_input(tree);

        self.handle_window_event(event);
        let response = tree.handle_window_event(&mut self.interaction_state, event);
        if let Some(mut output) = response.output {
            self.attach_ime_caret(&mut output);
            if let Some(window) = &self.window {
                self.platform_state.apply(window, &output);
            }
            // On web, IME state applies to the hidden input, not the window.
            // This runs synchronously inside the DOM event dispatch (winit
            // calls us from its listeners), which is what lets `focus()`
            // summon the keyboard on iOS: it stays in the user-gesture stack.
            #[cfg(target_arch = "wasm32")]
            self.apply_web_ime(&output);
        } else if matches!(event, winit::event::WindowEvent::RedrawRequested) {
            // Focus can change without an input event (programmatic
            // request_focus). Refreshing per frame closes that gap; every
            // application here is edge-detected, so a quiet frame costs
            // nothing beyond computing the output.
            let mut output = tree.platform_output(&self.interaction_state);
            self.attach_ime_caret(&mut output);
            if let Some(window) = &self.window {
                self.platform_state.apply(window, &output);
            }
            #[cfg(target_arch = "wasm32")]
            self.apply_web_ime(&output);
        }
        // Winit focused the canvas if this was a press; DOM focus goes back
        // to its owner before the browser can act on the change: the hidden
        // input while text input is enabled (which also summons the soft
        // keyboard owed by a press, at the release inside the tap's user
        // activation), otherwise the focused view's element.
        #[cfg(target_arch = "wasm32")]
        {
            let ime_enabled = self.web_ime.as_ref().is_some_and(|ime| ime.is_enabled());
            if let Some(ime) = &self.web_ime {
                ime.settle_focus();
            }
            if !ime_enabled && let Some(bridge) = &self.web_a11y {
                bridge.keep_dom_focus();
            }
        }

        // Mark accessibility tree dirty on events that can change the tree
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        if let Some(bridge) = &mut self.a11y_bridge {
            bridge.mark_dirty();
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(bridge) = &mut self.web_a11y {
            bridge.mark_dirty();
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
        }
    }

    /// Dispatches a key or IME event that did not come through winit.
    ///
    /// This is the entry point for text input from sources winit cannot
    /// carry: the web hidden-input driver, and tooling that replays input
    /// into a running app (winit's own `KeyEvent` cannot be constructed
    /// outside winit). The event takes the same path as a real keystroke —
    /// tree dispatch, then platform output (cursor, IME state) applied to
    /// the window — and returns whether the tree consumed it.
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
        if let Some(window) = &self.window {
            self.platform_state.apply(window, &output);
        }
        #[cfg(target_arch = "wasm32")]
        self.apply_web_ime(&output);

        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        if let Some(bridge) = &mut self.a11y_bridge {
            bridge.mark_dirty();
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(bridge) = &mut self.web_a11y {
            bridge.mark_dirty();
        }

        consumed
    }

    /// Drains the web text-input driver's queue into the tree.
    ///
    /// Runs at the top of [`dispatch_event`](Self::dispatch_event): the
    /// driver wakes the loop after queueing, so a `RedrawRequested` dispatch
    /// is guaranteed to follow promptly even without further input.
    #[cfg(target_arch = "wasm32")]
    fn pump_web_input(&mut self, tree: &mut crate::layout::ViewTree) {
        let events = match &self.web_ime {
            Some(ime) => ime.drain_events(),
            None => return,
        };
        for event in events {
            self.dispatch_text_input(tree, event);
        }
    }

    /// Applies IME-related platform output to the web text-input driver.
    ///
    /// Enable/disable are edge-triggered on `ime_allowed`, mirroring the
    /// `set_ime_allowed` edge detection `WinitState::apply` does on native.
    /// Content type is applied before the enable edge — mobile browsers may
    /// only honor keyboard-selecting attributes at focus time.
    #[cfg(target_arch = "wasm32")]
    fn apply_web_ime(&mut self, output: &crate::api::PlatformOutput) {
        let Some(ime) = &self.web_ime else {
            return;
        };
        if output.ime_allowed {
            ime.set_content_type(output.ime_content_type.unwrap_or_default());
        }
        if output.ime_allowed != self.web_ime_allowed {
            self.web_ime_allowed = output.ime_allowed;
            if output.ime_allowed {
                ime.enable();
            } else {
                ime.disable();
            }
        } else if output.ime_summon {
            ime.summon_keyboard();
        }
        if output.ime_allowed {
            if let Some(rect) = &output.ime_cursor_rect {
                ime.set_caret_rect(rect);
            }
            if let Some(surrounding) = &output.ime_surrounding_text {
                ime.sync_surrounding_text(surrounding);
            }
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
        self.compositor.to_logical(physical_x, physical_y)
    }

    /// Returns a reference to the underlying Compositor.
    ///
    /// Use this for advanced rendering scenarios that need direct
    /// Compositor access (e.g., custom render passes, overlay compositing).
    #[inline]
    pub fn compositor(&self) -> &Compositor {
        &self.compositor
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
        if loaded > 0
            && let Some(window) = &self.window
        {
            window.request_redraw();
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
        if let Some(window) = &self.window {
            window.request_redraw();
        }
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
    /// is fetched at most once, with capped retries on failure.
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
        if let (Some(fallback), Some(window)) = (&self.font_fallback, &self.window) {
            let wake = Arc::clone(window);
            fallback.set_redraw_hook(move || wake.request_redraw());
        }
    }

    /// Loads fonts that finished fetching since the last frame. Called at
    /// frame start so this frame already renders with the new coverage.
    #[cfg(all(target_arch = "wasm32", feature = "text"))]
    fn apply_arrived_fallback_fonts(&mut self) {
        if let Some(fallback) = &mut self.font_fallback {
            fallback.apply_arrived(&mut self.compositor);
        }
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
    /// Returns `None` if the compositor hasn't been initialized.
    pub fn create_procedural_texture<F>(
        &mut self,
        width: u32,
        height: u32,
        generator: F,
        label: Option<&str>,
    ) -> Option<crate::api::TextureId>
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
    /// Returns `None` if the compositor hasn't been initialized.
    pub fn load_rgba_texture(
        &mut self,
        width: u32,
        height: u32,
        pixels: &[u8],
        label: Option<&str>,
    ) -> Option<crate::api::TextureId> {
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
    /// Returns `None` if the compositor hasn't been initialized.
    pub fn load_rgba_texture_with_options(
        &mut self,
        width: u32,
        height: u32,
        pixels: &[u8],
        label: Option<&str>,
        options: crate::backend::textures::TextureOptions,
    ) -> Option<crate::api::TextureId> {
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
    /// [`View::svg_image`](crate::View::svg_image) sources are rasterized at
    /// their laid-out physical size.
    ///
    /// Call after [`layout_view_tree`](Self::layout_view_tree) each frame,
    /// before quads are generated. Results are cached by content (and size,
    /// for SVG), so steady-state frames only walk the tree and hit the cache.
    /// Views whose bytes fail to decode are skipped with a warning and render
    /// no image.
    pub fn resolve_images(&mut self, tree: &mut crate::layout::ViewTree) {
        let scale = self.scale_factor();
        super::image_resolve::resolve_images(
            &mut self.textures,
            &self.device,
            &self.queue,
            self.compositor.texture_bind_group_layout(),
            tree,
            scale,
        );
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
    /// Like [`load_image`](Self::load_image), but accepts [`TextureOptions`] for
    /// mipmapping and other settings.
    ///
    /// Returns `None` if the compositor hasn't been initialized.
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
    /// * `time` - Current time in seconds for animated effects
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
        time: f32,
    ) -> Result<Frame<'_, 'window>, RenderError> {
        // Acquire surface texture upfront
        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Timeout => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout));
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                // Reconfigure the surface so the next get_current_texture()
                // returns a texture matching the current config dimensions.
                self.surface.configure(&self.device, &self.surface_config);
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Outdated));
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost));
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                return Err(RenderError::SurfaceOccluded);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Validation));
            }
        };
        let view = output.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.render_format),
            ..Default::default()
        });

        Ok(Frame {
            renderer: self,
            output,
            view,
            clear_color,
            time,
            quads: None,
            cursor: None, // None means use renderer's internal cursor
            texture: None,
            texture_id: None,
            accumulated_quads: None,
            #[cfg(feature = "text")]
            extra_text_instances: None,
            rtt_trees: Vec::new(),
            clipped_groups: None,
            scroll_containers: Vec::new(),
            screen_composites: Vec::new(),
            rebuild_counter: 0,
            content_quiescent: false,
            fade_layers: Vec::new(),
            platform_cursor: None,
            platform_ime: None,
            filtered_quads: None,
        })
    }

    /// Queues text for rendering in the next frame.
    ///
    /// Returns a [`TextBuilder`] for configuring the text. Call `.queue()` to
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

    /// Computes layout for a ViewTree using the internal text measurer.
    ///
    /// This is a convenience method that calls `tree.compute_layout_with_text()`
    /// using the Renderer's internal TextRenderer for measurement. Without the
    /// `text` feature, measurement uses the measurer installed via
    /// [`set_text_measurer`](Self::set_text_measurer), or measures text as
    /// zero-size if none is installed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// renderer.layout_view_tree(&mut tree, window_width, window_height)?;
    /// renderer.frame(clear, time)?.view_tree(&tree).present()?;
    /// ```
    pub fn layout_view_tree(
        &mut self,
        tree: &mut crate::layout::ViewTree,
        width: f32,
        height: f32,
    ) -> Result<(), crate::layout::LayoutError> {
        // Automatically sync scale factor so users don't have to
        tree.set_scale_factor(self.scale_factor);
        // Text tiers resolve against the app's tokens before text is measured.
        tree.set_design_tokens(self.design_tokens);

        #[cfg(feature = "text")]
        {
            let text_renderer = self
                .compositor
                .text_renderer_mut()
                .ok_or(crate::layout::LayoutError::TextMeasurerNotAvailable)?;
            tree.compute_layout_with_text(width, height, text_renderer)?;
        }
        #[cfg(not(feature = "text"))]
        match self.text_measurer.as_mut() {
            Some(measurer) => tree.compute_layout_with_text(width, height, measurer)?,
            None => tree.compute_layout_with_text(width, height, &mut ZeroTextMeasurer)?,
        }

        // Auto-initialize animation state for any new interactive views
        let default_transition = self.default_transition();
        self.interaction_state
            .init_animations_from_tree(tree, default_transition);

        // Also initialize for overlay trees (dropdowns, modals, tooltips)
        for overlay in tree.overlays() {
            self.interaction_state
                .init_animations_from_tree(&overlay.tree, default_transition);
        }

        // Apply value spring overrides to layout properties (e.g., width_percent)
        // and re-layout if any were applied. This is the pre-layout pass that
        // ensures animated layout properties affect Taffy node dimensions.
        if tree.apply_value_overrides_to_layout(&self.interaction_state) {
            tree.compute_layout(width, height)?;
        }

        // Reconcile presence (enter/move/re-enter detection) against the final
        // laid-out bounds, for the main tree and every overlay tree. Seeding
        // here — not in the per-frame presence tick — makes
        // `has_active_presence` truthful immediately after layout, so a
        // rebuild that starts an animation forces the next frame even in loops
        // that decided their redraw flags before layout ran. The tick
        // (`InteractionContext::update_presence_animations`) re-reconciles
        // idempotently and must still run after this, since ghosts may only
        // be dropped once a re-entering key has read their progress.
        let motion = tree.motion_preference();
        self.interaction_state.reconcile_presence(tree, motion);
        for overlay in tree.overlays() {
            self.interaction_state
                .reconcile_presence(&overlay.tree, motion);
        }

        Ok(())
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
    /// Use [`RendererBuilder::with_feedback()`] or [`Renderer::new_with_feedback()`].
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

/// Window-based renderer constructors.
impl Renderer<'static> {
    /// Creates a renderer and window from window attributes.
    ///
    /// This is the recommended way to create a renderer for desktop applications.
    /// It creates the window invisibly, initialises the GPU and accessibility
    /// bridge, then shows the window — guaranteeing the correct initialisation
    /// order for AccessKit / VoiceOver.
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
        // The token is unconditional: it identifies this launch rather than
        // this application, and a caller has no way to supply one through
        // `attrs`. Any app id the caller already set is left alone.
        let attrs = crate::platform::winit::apply_desktop_identity(attrs, event_loop, None);
        // The title is taken here because it cannot be taken back from the
        // window: `Window::title()` is empty on X11 and Wayland.
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        let window_title = attrs.title.clone();
        let window = Arc::new(event_loop.create_window(attrs.with_visible(false))?);

        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;
        let mut renderer =
            Self::with_config(window.clone(), size.width, size.height, config).await?;
        renderer.set_scale_factor(scale_factor);

        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        {
            renderer.a11y_bridge = Some(crate::a11y::AccessibilityBridge::new(
                event_loop,
                &window,
                window_title,
            ));
        }

        window.set_visible(true);
        // Reconfigure the surface now that the window is visible.
        // On macOS, configuring a surface on an invisible window sets
        // drawableSize on the CAMetalLayer, but the layer may not apply
        // it until the view has a backing store (i.e., is visible).
        let visible_size = window.inner_size();
        renderer.resize(visible_size.width, visible_size.height);
        renderer.set_window(Arc::clone(&window));
        Ok((renderer, window))
    }

    /// Creates a new renderer from an existing Arc<Window>.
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
        {
            if window.is_visible() != Some(true) {
                // A caller who built the window itself keeps its title; every
                // platform that can report one reports it here.
                let title = window.title();
                renderer.a11y_bridge = Some(crate::a11y::AccessibilityBridge::new(
                    event_loop, &window, title,
                ));
                window.set_visible(true);
            } else {
                tracing::warn!(
                    "Window is already visible — AccessKit adapter not created. \
                     Create the window with .with_visible(false) to enable accessibility."
                );
            }
        }

        renderer.set_window(window);
        Ok(renderer)
    }
}

/// A frame being built for rendering.
///
/// Collects draw commands via builder methods, then executes them
/// all when [`present()`](Self::present) is called.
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
pub struct Frame<'r, 'window> {
    renderer: &'r mut Renderer<'window>,
    output: wgpu::SurfaceTexture,
    view: wgpu::TextureView,
    clear_color: wgpu::Color,
    time: f32,
    quads: Option<&'r [Quad]>,
    cursor: Option<&'r CursorPosition>,
    /// Texture bind group for quads that use textures
    texture: Option<&'r wgpu::BindGroup>,
    /// Texture ID for deferred bind group lookup (avoids borrow conflicts)
    texture_id: Option<crate::api::TextureId>,
    /// Quads accumulated from ViewTrees and `quads()` calls, z-sorted at
    /// `present()`. `None` until the first tree (or post-tree quads) arrives.
    accumulated_quads: Option<Vec<Quad>>,
    /// Additional text instances (e.g., from IME preedit rendering)
    #[cfg(feature = "text")]
    extra_text_instances: Option<&'r [crate::TextInstance]>,
    /// ViewTrees that need render-to-texture due to active RenderTransform.
    rtt_trees: Vec<RttTree>,
    /// Clipped quad groups for scissor-based overflow rendering.
    clipped_groups: Option<Vec<crate::layout::ClippedQuadGroup>>,
    /// Scroll containers detected during scene generation (includes cached
    /// containers whose subtrees were skipped).
    scroll_containers: Vec<crate::layout::ScrollContainerInfo>,
    /// Each screen of an in-flight transition, and where its rendered image
    /// lands this frame. Filled alongside the screens' untransformed groups.
    screen_composites: Vec<crate::compositor::ScreenComposite>,
    /// ViewTree rebuild counter for content layer cache validity.
    rebuild_counter: u64,
    /// True if no content-cache bypass condition was active when the scene
    /// was generated (`!ViewTree::should_bypass_content_caches`). Content
    /// layer RTTs rendered this frame hold settled values and may be reused;
    /// defaults to `false` so paths that never compute it can't validate
    /// in-motion snapshots.
    content_quiescent: bool,
    /// Fading subtrees lifted out of the clipped scene for group-opacity
    /// compositing, with the overlay phase (`None` = main tree) each belongs to.
    fade_layers: Vec<(crate::layout::FadeLayer, Option<usize>)>,
    /// Cursor from the last ViewTree processed (for PlatformOutput).
    platform_cursor: Option<crate::api::CursorStyle>,
    /// Text-input state of the focused view (for PlatformOutput);
    /// `Some` means the focused view wants IME input.
    platform_ime: Option<crate::layout::FocusedIme>,
    /// Filtered quads after occlusion culling (allocated only when quads are culled).
    filtered_quads: Option<Vec<Quad>>,
}

/// Stores data for a ViewTree that needs render-to-texture.
///
/// When a ViewTree has an active `RenderTransform` (scale != 1.0 or opacity < 1.0),
/// it's rendered to an offscreen texture first, then composited with the transform
/// applied. This prevents font atlas exhaustion during scale animations.
struct RttTree {
    /// Untransformed quads to render to the offscreen texture
    quads: Vec<Quad>,
    /// Untransformed positioned text to render to the offscreen texture
    text: Vec<crate::layout::PositionedText>,
    /// Bounds of the ViewTree (x, y, width, height)
    bounds: crate::layout::Rect,
    /// The render transform to apply during compositing
    transform: crate::layout::RenderTransform,
    /// Base z-index for z-ordering with other content
    base_z: f32,
}

impl<'r, 'window> Frame<'r, 'window> {
    /// Adds quads to render.
    ///
    /// Quads are rendered first (background layer). When using backdrop effects,
    /// these become the background that gets blurred.
    ///
    /// Coordinates are in logical pixels; HiDPI scaling is automatic.
    /// Materials (shadows, borders, gradients) are auto-registered with the compositor.
    ///
    /// When used with [`view_tree`](Self::view_tree) /
    /// [`animated_view_tree`](Self::animated_view_tree), quads join the
    /// accumulated scene and are z-sorted with the tree content — this works
    /// whether `quads()` is called before or after the tree. On a quads-only
    /// frame, replaces any previously set quads (and borrows the slice
    /// directly, no copy).
    #[inline]
    pub fn quads(mut self, quads: &'r [Quad]) -> Self {
        if self.accumulated_quads.is_some() {
            self.extend_quads(quads.to_vec());
        } else {
            self.quads = Some(quads);
        }
        self
    }

    /// Submits pre-built [`ClippedQuadGroup`](crate::layout::ClippedQuadGroup)s
    /// directly, bypassing the [`ViewTree`](crate::layout::ViewTree) path.
    ///
    /// Use this when the app composes its own scene and already produces
    /// groups with the clip rects, clip shapes, alpha masks, and overlay
    /// indices it wants. `present()` will take the clipped rendering path
    /// (scissor-based, supports `Overflow::Hidden` semantics and nested
    /// backdrop regions) instead of the default auto-backdrop path.
    ///
    /// Replaces any groups previously set — including groups generated by
    /// [`view_tree()`](Self::view_tree). Mixing the two APIs in the same
    /// frame is not supported; pick one.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let groups = vec![ClippedQuadGroup {
    ///     clip_rect: None,
    ///     clip_shapes: vec![],
    ///     alpha_mask: None,
    ///     quads: my_scene_quads,
    ///     overlay_index: None,
    ///     scroll_container_key: None,
    /// }];
    ///
    /// renderer.frame(clear, time)?
    ///     .clipped_groups(groups)
    ///     .present()?;
    /// ```
    #[inline]
    pub fn clipped_groups(mut self, groups: Vec<crate::layout::ClippedQuadGroup>) -> Self {
        self.clipped_groups = Some(groups);
        self
    }

    /// Overrides the cursor position for cursor-relative lighting effects.
    ///
    /// By default, Frame uses the renderer's internal cursor position which is
    /// automatically updated by [`Renderer::handle_window_event`]. Use this
    /// method only if you need to override that behavior.
    ///
    /// Materials with `dynamic_lighting(LightingMode::Cursor, strength)` will
    /// shift their specular highlights based on this position.
    #[inline]
    pub fn cursor(mut self, cursor: &'r CursorPosition) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// Binds a texture for quads that use textures.
    ///
    /// When quads have `with_texture(texture_id, blend)` set, the compositor
    /// samples from this bound texture. Only one texture can be bound per frame.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Load texture once
    /// let layout = renderer.texture_bind_group_layout().unwrap();
    /// let tex_id = renderer.textures_mut().load_png(
    ///     renderer.device(),
    ///     renderer.queue(),
    ///     layout,
    ///     include_bytes!("assets/icon.png"),
    ///     Some("Icon"),
    /// )?;
    ///
    /// // Each frame
    /// let bind_group = renderer.textures().bind_group(tex_id).unwrap();
    /// renderer.frame(clear, time)?
    ///     .with_texture(bind_group)
    ///     .quads(&[
    ///         Quad::new()
    ///             .at(100.0, 100.0)
    ///             .size(64.0, 64.0)
    ///             .with_texture(tex_id, 1.0)
    ///     ])
    ///     .present()?;
    /// ```
    #[inline]
    pub fn with_texture(mut self, bind_group: &'r wgpu::BindGroup) -> Self {
        self.texture = Some(bind_group);
        self
    }

    /// Sets a texture by ID for deferred bind group lookup.
    ///
    /// This avoids borrow checker conflicts when the texture bind group
    /// lookup would conflict with mutable borrows of the renderer.
    /// The bind group is looked up during `present()`.
    ///
    /// # Example
    /// ```ignore
    /// let texture_id = renderer.load_rgba_texture(64, 64, &pixels, None)?;
    /// renderer.frame(clear, time)?
    ///     .with_texture_id(texture_id)
    ///     .quads(&quads)
    ///     .present()?;
    /// ```
    #[inline]
    pub fn with_texture_id(mut self, id: crate::api::TextureId) -> Self {
        self.texture_id = Some(id);
        self
    }

    /// Gets the cursor the pointer shows over `tree`'s hovered views.
    fn cursor_for_hovered_view(&self, tree: &crate::layout::ViewTree) -> crate::api::CursorStyle {
        tree.hovered_cursor(&self.renderer.interaction_state)
    }

    /// Captures both cursor and IME state from the ViewTree for PlatformOutput.
    fn capture_platform_state(&mut self, tree: &crate::layout::ViewTree) {
        self.platform_cursor = Some(self.cursor_for_hovered_view(tree));
        self.platform_ime = tree.focused_ime(&self.renderer.interaction_state);
    }

    /// Queues a scene's positioned text for rasterization — or, without the
    /// `text` feature, skips it with a one-time debug line (scenes generate
    /// text regardless of features; only the glyph pipeline is missing).
    fn queue_scene_text(&mut self, text: Vec<crate::layout::PositionedText>) {
        #[cfg(feature = "text")]
        self.renderer.compositor.queue_positioned_text(text);
        #[cfg(not(feature = "text"))]
        crate::compositor::note_dropped_text(text.len());
    }

    /// Updates foreign texture destination rects from ViewTree layout positions.
    ///
    /// Scans the view tree for views with `foreign_texture_id` set and
    /// automatically configures their screen-space compositing rects.
    fn sync_foreign_viewports(&mut self, tree: &crate::layout::ViewTree) {
        let viewports = tree.collect_foreign_viewports();
        for vp in viewports {
            self.renderer
                .set_foreign_texture_dest(vp.id, vp.dest_rect, vp.opacity, vp.z_index);
        }
    }

    /// Renders a ViewTree, including both quads and positioned text.
    ///
    /// Automatically re-layouts the tree before rendering. Accumulates: call
    /// again to layer another tree on top — trees composite by z-index, with
    /// later calls drawing above earlier ones at equal z. Each tree gets the
    /// full pipeline: overlays, RTT compositing for transformed trees, and
    /// platform cursor/IME capture.
    ///
    /// For interactive UIs with hover/press/focus styles, use
    /// [`animated_view_tree`](Self::animated_view_tree) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // One tree:
    /// renderer.frame(clear, time)?
    ///     .view_tree(&mut tree)
    ///     .present()?;
    ///
    /// // Layered — same verb, called again:
    /// renderer.frame(clear, time)?
    ///     .view_tree(&mut main_tree)
    ///     .view_tree(&mut modal_tree)
    ///     .present()?;
    /// ```
    #[must_use]
    pub fn view_tree(mut self, tree: &mut crate::layout::ViewTree) -> Self {
        self.accumulate_tree(tree, false);
        self
    }

    /// Renders a ViewTree with animated interactive styles.
    ///
    /// This is the primary method for rendering interactive UIs. It automatically:
    /// 1. Re-layouts the tree (handles resize, text measurement)
    /// 2. Applies interactive style transitions (hover, focus, pressed)
    /// 3. Generates render data for the frame
    /// 4. Pushes the accessibility tree to the OS (desktop AccessKit bridge)
    ///
    /// Accumulates: call again to layer another tree on top — trees composite
    /// by z-index, with later calls drawing above earlier ones at equal z.
    ///
    /// # Example
    ///
    /// ```ignore
    /// renderer.frame(clear_color, time)?
    ///     .animated_view_tree(&mut view_tree)
    ///     .present()?;
    /// ```
    #[must_use]
    pub fn animated_view_tree(mut self, tree: &mut crate::layout::ViewTree) -> Self {
        self.accumulate_tree(tree, true);
        self
    }

    /// Accumulates one ViewTree into the frame: layout → platform state →
    /// RTT-or-direct rendering (with per-tree overlays) → a11y (animated only).
    ///
    /// Every tree verb funnels through here, so a lone tree and the Nth
    /// layered tree take the same path with the same capabilities.
    fn accumulate_tree(&mut self, tree: &mut crate::layout::ViewTree, animated: bool) {
        let (w, h) = self.renderer.size();
        if let Err(e) = self.renderer.layout_view_tree(tree, w, h) {
            let verb = if animated {
                "animated_view_tree"
            } else {
                "view_tree"
            };
            eprintln!("Layout error in {verb}: {e}");
            return;
        }

        if animated {
            self.sync_accessibility(tree);
        }

        // Platform state accumulates across trees: the last tree with a
        // non-default cursor wins, and any tree with a focused IME view
        // enables IME. For a single tree this matches capturing directly.
        let cursor = self.cursor_for_hovered_view(tree);
        if cursor != crate::api::CursorStyle::Default || self.platform_cursor.is_none() {
            self.platform_cursor = Some(cursor);
        }
        if let Some(ime) = tree.focused_ime(&self.renderer.interaction_state) {
            self.platform_ime = Some(ime);
        }

        // Auto-sync foreign texture viewports from layout
        self.sync_foreign_viewports(tree);

        // Set frame time for ContinuousAnimation evaluation
        if animated {
            self.renderer.interaction_state.set_time(self.time);
        }

        if tree.needs_rtt() {
            // Active RenderTransform: defer to an offscreen texture rendered
            // at present() time, composited with the transform applied.
            let bounds = tree.cached_bounds().unwrap_or_default();
            let transform = tree.transform().cloned().unwrap_or_default();
            let (quads, text) = if animated {
                tree.generate_animated_render_data_untransformed(&self.renderer.interaction_state)
            } else {
                tree.generate_render_data_untransformed()
            };
            let base_z = quads
                .iter()
                .map(|q| q.position[2])
                .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                .unwrap_or(0.0);
            self.rtt_trees.push(RttTree {
                quads,
                text,
                bounds,
                transform,
                base_z,
            });
        } else {
            let (mut quads, text) = if animated {
                tree.generate_animated_render_data(&self.renderer.interaction_state)
            } else {
                tree.generate_render_data()
            };
            self.queue_scene_text(text);

            // Render overlays into this tree's batch before it is appended,
            // so each tree carries its own overlays at its own z (use logical
            // size to match main tree coordinates).
            let (viewport_w, viewport_h) = self.renderer.compositor.logical_size();
            self.render_overlays(tree, &mut quads, viewport_w, viewport_h, animated);

            self.extend_quads(quads);
        }
    }

    /// Performs what assistive technology asked for since the last frame, then
    /// publishes the tree — to the OS through AccessKit on desktop, to the DOM
    /// as ARIA elements in the browser.
    ///
    /// Runs on the laid-out tree an animated frame renders, on either render
    /// path: after layout, so an activation's synthesized click lands on the
    /// view as painted; before scene generation, so a focus it moves shows
    /// this frame and the published tree already carries it.
    #[cfg_attr(
        all(not(feature = "a11y"), not(target_arch = "wasm32")),
        allow(unused_variables, clippy::unused_self)
    )]
    fn sync_accessibility(&mut self, tree: &mut crate::layout::ViewTree) {
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        if let Some(bridge) = &mut self.renderer.a11y_bridge {
            let actions = bridge.drain_actions(tree);
            if !actions.is_empty() {
                for action in actions {
                    tree.perform_accessibility_action(&mut self.renderer.interaction_state, action);
                }
                bridge.mark_dirty();
            }
            let focused = tree.accessibility_focus(&self.renderer.interaction_state);
            bridge.update(tree, focused);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(bridge) = &mut self.renderer.web_a11y {
            let actions = bridge.drain_actions(tree);
            if !actions.is_empty() {
                for action in actions {
                    tree.perform_accessibility_action(&mut self.renderer.interaction_state, action);
                }
                bridge.mark_dirty();
            }
            let focused = tree.accessibility_focus(&self.renderer.interaction_state);
            // While a text field is focused the hidden input holds DOM focus
            // for typing and composition; taking it would close the keyboard.
            let focus_owner = if self
                .renderer
                .web_ime
                .as_ref()
                .is_some_and(|ime| ime.is_enabled())
            {
                crate::a11y::DomFocusOwner::TextInput
            } else {
                crate::a11y::DomFocusOwner::Bridge
            };
            if let Err(error) = bridge.update(tree, focused, focus_owner) {
                tracing::warn!(%error, "web accessibility tree not published");
            }
        }
    }

    /// Appends extra quads on top of the view tree output.
    ///
    /// Use this for overlay rendering (e.g. inspector highlights) that should
    /// appear above the view tree but doesn't come from a ViewTree itself.
    /// Must be called after [`animated_view_tree`](Self::animated_view_tree).
    pub fn overlay_quads(mut self, extra: &[Quad]) -> Self {
        if let Some(ref mut accumulated) = self.accumulated_quads {
            accumulated.extend_from_slice(extra);
        }
        self
    }

    /// Like [`animated_view_tree`](Self::animated_view_tree), but with scissor-based
    /// clipping for views with `Overflow::Hidden`.
    ///
    /// Use this when your ViewTree contains elements that need overflow clipping,
    /// such as scroll containers or virtualized lists.
    ///
    /// # Arguments
    ///
    /// * `tree` - The ViewTree to render
    /// * `alpha` - Interpolation factor (0.0-1.0) from [`Engine::interpolation_alpha`].
    ///   Used to interpolate scroll offsets for smooth scrolling.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // In your render loop:
    /// engine.update_timing();
    /// while engine.consume_tick() {
    ///     engine.tick_view_tree_animations(&mut view_tree);
    ///     // Update scroll physics, then:
    ///     view_tree.set_scroll_offset_by_key("content", 0.0, -offset);
    /// }
    ///
    /// let alpha = engine.interpolation_alpha();
    /// renderer.frame(clear_color, time)?
    ///     .animated_clipped_view_tree(&mut view_tree, alpha)
    ///     .present()?;
    /// ```
    #[must_use]
    pub fn animated_clipped_view_tree(
        mut self,
        tree: &mut crate::layout::ViewTree,
        alpha: f32,
    ) -> Self {
        self.sync_accessibility(tree);

        // Capture cursor and IME state for platform output
        self.capture_platform_state(tree);

        // Set frame time for ContinuousAnimation evaluation
        self.renderer.interaction_state.set_time(self.time);

        // Query which scroll containers have valid content layer caches.
        // Their subtrees will be skipped during scene generation — the compositor
        // blits the cached RTT texture instead of re-rendering.
        //
        // `should_bypass_content_caches` bundles the whole-frame update
        // signals (springs, instant state flips, ripples/reveals, continuous
        // and presence animations); when any is active, fresh groups are
        // generated and Phase 0b re-renders the RTTs. Scroll motion is *not*
        // a whole-frame signal: validity is per container — an offset within
        // the recorded coverage keeps serving the cached texture, past it the
        // container (alone) re-renders at a new canonical offset.
        let rebuild = tree.rebuild_counter();
        let quiescent = !tree.should_bypass_content_caches(&self.renderer.interaction_state);
        self.content_quiescent = quiescent;
        let cached_keys = if quiescent {
            self.renderer
                .compositor
                .valid_content_layer_keys_for_frame(tree, alpha, rebuild)
        } else {
            std::collections::HashSet::new()
        };

        // Generate scene (quads + text) in a single tree walk, skipping cached containers
        let scene = tree.generate_clipped_scene_with_cache(
            &self.renderer.interaction_state,
            alpha,
            &cached_keys,
        );
        // The scene now reflects any interaction flip; acknowledge the edge so
        // steady-state frames can serve the cache again.
        self.renderer.interaction_state.clear_state_changed();
        self.queue_scene_text(scene.text);

        self.clipped_groups = Some(scene.quad_groups);
        self.scroll_containers = scene.scroll_containers;
        self.rebuild_counter = rebuild;
        self.fade_layers
            .extend(scene.fade_layers.into_iter().map(|l| (l, None)));

        // Render overlays as separate per-overlay clipped groups.
        // Each overlay gets its own group with overlay_index set, so that
        // render_clipped_quads can interleave overlay quads and text correctly
        // (overlay backgrounds must occlude main-tree text).
        let (viewport_w, viewport_h) = self.renderer.compositor.logical_size();
        self.render_overlay_groups(tree, viewport_w, viewport_h);

        self
    }

    /// Renders overlay layers on top of the main tree.
    ///
    /// For each overlay:
    /// 1. If backdrop exists, render backdrop quad (dim/blur)
    /// 2. Render overlay's ViewTree content (with entry/exit transition transforms)
    ///
    /// Z-ordering: Each overlay gets a z-offset of 1000 * (index + 1) to ensure
    /// proper layering above main content.
    ///
    /// Transitions: Applies opacity, scale, and offset transforms based on the
    /// overlay's animation progress.
    fn render_overlays(
        &mut self,
        tree: &crate::layout::ViewTree,
        quads: &mut Vec<Quad>,
        viewport_w: f32,
        viewport_h: f32,
        animated: bool,
    ) {
        use crate::api::Style;

        // Z-offset between overlay layers (1000 provides room for complex UIs)
        const OVERLAY_Z_OFFSET: f32 = 1000.0;

        // Screen transition: two whole screens cross-animating in a band above
        // the main content and below the overlays. The non-clipped path
        // interleaves quads and text by z-index, so the per-screen z-banding
        // (back screen below front screen) yields correct occlusion for free.
        if let Some(st) = tree.screen_transition() {
            let (st_quads, st_text) = crate::layout::collect_screen_transition_render_data(
                st,
                &self.renderer.interaction_state,
                (viewport_w, viewport_h),
                animated,
            );
            quads.extend(st_quads);
            self.queue_scene_text(st_text);
        }

        // Shared-element morphs: flying heroes in the band above both screens
        // and below overlays. Frozen content, so the flat path's z-sort
        // interleaves them correctly with everything else.
        if let Some(se) = tree.shared_transition() {
            let (se_quads, se_text) = crate::layout::collect_shared_element_render_data(se);
            quads.extend(se_quads);
            self.queue_scene_text(se_text);
        }

        let poses = overlay_poses(tree, viewport_w, viewport_h, OVERLAY_Z_OFFSET);
        for (i, overlay) in tree.overlays().enumerate() {
            let base_z = OVERLAY_Z_OFFSET * (i + 1) as f32;
            let xform = poses[i];
            let opacity = xform.opacity;

            // Skip rendering if fully transparent
            if opacity < 0.001 {
                continue;
            }

            // 1. Render backdrop if present (with transition opacity)
            if let Some(backdrop) = &overlay.backdrop {
                let mut backdrop_style = Style::new();

                // Set dim color if present (apply transition opacity)
                if let Some(mut color) = backdrop.color {
                    color.a *= opacity;
                    backdrop_style = backdrop_style.background(color);
                }

                // Set blur if present (scale blur with opacity for smooth fade)
                if backdrop.blur_radius > 0.0 {
                    let blur = backdrop.blur_radius * opacity;
                    backdrop_style = backdrop_style.backdrop(blur);
                }

                // Only add quad if there's something to render
                if backdrop.color.is_some() || backdrop.blur_radius > 0.0 {
                    let backdrop_quad = Quad::new()
                        .at(0.0, 0.0)
                        .z(base_z)
                        .size(viewport_w, viewport_h)
                        .with_style(backdrop_style);
                    quads.push(backdrop_quad);
                }
            }

            // 2. Render overlay tree content (with transition transforms)
            // Use external interaction state for overlays as well
            let (overlay_quads, overlay_text) = if animated {
                overlay
                    .tree
                    .generate_animated_render_data(&self.renderer.interaction_state)
            } else {
                overlay.tree.generate_render_data()
            };

            // Apply transforms to quads
            for mut quad in overlay_quads {
                xform.apply_quad(&mut quad);
                quads.push(quad);
            }

            // Apply transforms to text
            let offset_text: Vec<_> = overlay_text
                .into_iter()
                .map(|mut t| {
                    xform.apply_text(&mut t);
                    t
                })
                .collect();
            self.queue_scene_text(offset_text);

            // Capture cursor from overlay tree (overlays are on top, so they take priority)
            let overlay_cursor = self.cursor_for_hovered_view(&overlay.tree);
            if overlay_cursor != crate::api::CursorStyle::Default {
                self.platform_cursor = Some(overlay_cursor);
            }
        }
    }

    /// Renders overlay layers as separate [`ClippedQuadGroup`]s for the clipped path.
    ///
    /// Unlike [`render_overlays`] which appends to a flat `Vec<Quad>`, this method
    /// generates clipped quad groups per overlay using [`ViewTree::generate_clipped_scene`],
    /// preserving `Overflow::Hidden` clipping within overlay trees. Each group gets
    /// `overlay_index` set so [`render_clipped_quads`] can interleave overlay quads
    /// and text in per-overlay phases, ensuring overlay backgrounds occlude main-tree text.
    fn render_overlay_groups(
        &mut self,
        tree: &mut crate::layout::ViewTree,
        viewport_w: f32,
        viewport_h: f32,
    ) {
        use crate::api::Style;
        use crate::layout::LayerTransform;

        const OVERLAY_Z_OFFSET: f32 = 1000.0;

        // Screen transition: each screen's clipped groups, untransformed and
        // tagged with `screen_layer`, plus where that screen's rendered image
        // goes. The compositor renders each screen into a target of its own and
        // composites it between the main content and the overlays — correct
        // two-screen occlusion without a depth buffer, and an isolated layer
        // per screen.
        if let Some(st) = tree.screen_transition() {
            for layer in crate::layout::collect_screen_transition_layers(
                st,
                &self.renderer.interaction_state,
                (viewport_w, viewport_h),
            ) {
                let bounds = [
                    layer.bounds.x,
                    layer.bounds.y,
                    layer.bounds.width,
                    layer.bounds.height,
                ];
                self.screen_composites
                    .push(crate::compositor::ScreenComposite {
                        layer: layer.layer,
                        content_key: (st.id(), st.content_generation()),
                        cacheable: layer.content_is_static,
                        bounds,
                        dest_rect: layer.transform.apply_rect(bounds),
                        opacity: layer.transform.opacity,
                    });
                if let Some(ref mut groups) = self.clipped_groups {
                    groups.extend(layer.groups);
                }
                self.queue_scene_text(layer.text);
            }
        }

        // Shared-element morphs: one group per flying hero, clipped to its
        // interpolated rounded rect and tagged `shared_element` so the
        // compositor renders the shared phase between the screen phases and
        // the overlays.
        if let Some(se) = tree.shared_transition() {
            let (se_groups, se_text) = crate::layout::collect_shared_element_clipped(se);
            if let Some(ref mut groups) = self.clipped_groups {
                groups.extend(se_groups);
            }
            self.queue_scene_text(se_text);
        }

        let poses = overlay_poses(tree, viewport_w, viewport_h, OVERLAY_Z_OFFSET);
        for (i, overlay) in tree.overlays_mut().enumerate() {
            let base_z = OVERLAY_Z_OFFSET * (i + 1) as f32;
            let xform = poses[i];
            let opacity = xform.opacity;

            if opacity < 0.001 {
                continue;
            }

            // 1. Backdrop quad (dim/blur) — own unclipped group
            if let Some(backdrop) = &overlay.backdrop {
                let mut backdrop_style = Style::new();

                if let Some(mut color) = backdrop.color {
                    color.a *= opacity;
                    backdrop_style = backdrop_style.background(color);
                }

                if backdrop.blur_radius > 0.0 {
                    let blur = backdrop.blur_radius * opacity;
                    backdrop_style = backdrop_style.backdrop(blur);
                }

                if (backdrop.color.is_some() || backdrop.blur_radius > 0.0)
                    && let Some(ref mut groups) = self.clipped_groups
                {
                    let backdrop_quad = Quad::new()
                        .at(0.0, 0.0)
                        .z(base_z)
                        .size(viewport_w, viewport_h)
                        .with_style(backdrop_style);
                    groups.push(crate::layout::ClippedQuadGroup {
                        clip_rect: None,
                        clip_shapes: Vec::new(),
                        alpha_mask: None,
                        filter: None,
                        quads: vec![backdrop_quad],
                        overlay_index: Some(i),
                        screen_layer: None,
                        shared_element: false,
                        isolated_layer: None,
                        scroll_container_key: None,
                    });
                }
            }

            // 2. Generate the overlay tree's clipped quads + text in one walk,
            //    through the tree's own persistent scene cache. Warm fragments
            //    are what exit-ghost capture freezes when a rebuild removes a
            //    presence-managed child (a dismissed toast), whether the
            //    rebuild is a `set_root` on a persistent overlay tree or a
            //    resolver's whole-tree swap through `set_overlay`.
            let scene = overlay
                .tree
                .generate_clipped_scene_for_overlay(&self.renderer.interaction_state, 1.0);
            let content_groups = scene.quad_groups;
            let content_text = scene.text;

            // 3. Push each clipped group with overlay transforms applied
            if let Some(ref mut groups) = self.clipped_groups {
                for mut group in content_groups {
                    for quad in &mut group.quads {
                        xform.apply_quad(quad);
                    }
                    xform.apply_clip(&mut group);
                    group.overlay_index = Some(i);
                    groups.push(group);
                }
            }

            // 4. Queue overlay text with transforms applied
            let offset_text: Vec<_> = content_text
                .into_iter()
                .map(|mut t| {
                    xform.apply_text(&mut t);
                    t
                })
                .collect();
            self.queue_scene_text(offset_text);

            // 5. Fade layers from the overlay's scene (a toast host's fading
            // children live here). The overlay's own transform applies to the
            // flattened content — except its opacity, which multiplies into
            // the layer's group fade so the blit carries the combined value.
            for layer in scene.fade_layers {
                let content_xform = LayerTransform {
                    opacity: 1.0,
                    ..xform
                };
                let mut layer_quads = layer.quads;
                for quad in &mut layer_quads {
                    content_xform.apply_quad(quad);
                }
                let mut layer_text = layer.text;
                for text in &mut layer_text {
                    content_xform.apply_text(text);
                }
                if let Some(layer) = crate::layout::FadeLayer::from_content(
                    layer.key,
                    layer.opacity * opacity,
                    layer_quads,
                    layer_text,
                ) {
                    self.fade_layers.push((layer, Some(i)));
                }
            }

            // Capture cursor
            let overlay_cursor = self.cursor_for_hovered_view(&overlay.tree);
            if overlay_cursor != crate::api::CursorStyle::Default {
                self.platform_cursor = Some(overlay_cursor);
            }
        }
    }

    /// Extends accumulated quads with a new batch.
    ///
    /// The first accumulation seeds the accumulator with any explicit
    /// [`quads()`](Self::quads) set beforehand, so those keep their
    /// explicit-first position ahead of tree content.
    fn extend_quads(&mut self, quads: Vec<Quad>) {
        if let Some(ref mut existing) = self.accumulated_quads {
            existing.extend(quads);
        } else {
            let mut accumulated = self.quads.take().map(<[Quad]>::to_vec).unwrap_or_default();
            accumulated.extend(quads);
            self.accumulated_quads = Some(accumulated);
        }
    }

    /// Adds pre-rendered text instances to the frame.
    ///
    /// Use this for advanced text scenarios like IME preedit rendering where
    /// you need direct control over text buffer creation and positioning.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // For IME preedit text with custom buffer
    /// let text_renderer = renderer.compositor_mut().text_renderer_mut().unwrap();
    /// let (buffer, start, end) = text_renderer.create_buffer_with_preedit(
    ///     text, cursor, preedit, font_size, line_height
    /// );
    /// let instances = text_renderer.prepare_buffer(&buffer, atlas, queue, pos, color);
    ///
    /// renderer.frame(clear, time)?
    ///     .quads(&quads)
    ///     .text_instances(&instances)
    ///     .present()?;
    /// ```
    ///
    /// Requires the `text` feature.
    #[must_use]
    #[cfg(feature = "text")]
    pub fn text_instances(mut self, instances: &'r [crate::TextInstance]) -> Self {
        self.extra_text_instances = Some(instances);
        self
    }

    /// Queues positioned text for rendering.
    ///
    /// Use this when you have text that doesn't come from a ViewTree
    /// (e.g., window titles in a compositor, floating damage numbers
    /// in a game HUD).
    ///
    /// Text is rendered in z-index order along with quads.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let title_text = PositionedText {
    ///     text: window.title.clone(),
    ///     x: titlebar_x + 12.0,
    ///     y: titlebar_y + 4.0,
    ///     text_scale: 1.0,
    ///     // ...
    /// };
    ///
    /// renderer.frame(clear, time)?
    ///     .quads(&decoration_quads)
    ///     .positioned_text(vec![title_text])
    ///     .present()?;
    /// ```
    #[must_use]
    #[cfg(feature = "text")]
    pub fn positioned_text(self, text: Vec<crate::layout::PositionedText>) -> Self {
        self.renderer.compositor.queue_positioned_text(text);
        self
    }

    /// Adds render data (quads + text) to the frame.
    ///
    /// Use this when you have pre-generated render data that doesn't
    /// come from a ViewTree. Keeps quads and text together, avoiding
    /// the awkward ordering of separate API calls.
    ///
    /// # Example (OS Compositor)
    ///
    /// ```ignore
    /// // Generate window chrome for each window
    /// let mut all_quads = Vec::new();
    /// let mut all_text = Vec::new();
    ///
    /// for window in windows {
    ///     all_quads.push(shadow_quad(window));
    ///     all_quads.push(titlebar_quad(window));
    ///     all_text.push(title_text(window));
    /// }
    ///
    /// renderer.frame(clear, time)?
    ///     .add_render_data(all_quads, all_text)
    ///     .present()?;
    /// ```
    ///
    /// # Example (Game HUD)
    ///
    /// ```ignore
    /// // Floating damage numbers from combat system
    /// let (damage_quads, damage_text) = generate_damage_popups(&combat_log);
    ///
    /// renderer.frame(clear, time)?
    ///     .view_tree(&mut hud_tree)           // Static HUD elements
    ///     .add_render_data(damage_quads, damage_text)  // Dynamic elements
    ///     .present()?;
    /// ```
    #[must_use]
    pub fn add_render_data(
        mut self,
        quads: Vec<Quad>,
        text: Vec<crate::layout::PositionedText>,
    ) -> Self {
        self.queue_scene_text(text);
        self.extend_quads(quads);
        self
    }

    /// Executes all draw commands and presents the frame.
    ///
    /// Automatically detects quads with backdrop blur materials and renders them
    /// correctly using multi-pass blur. No need to manually specify backdrop regions.
    ///
    /// Returns [`PlatformOutput`](crate::api::PlatformOutput) containing platform-specific
    /// side effects (cursor changes, etc.) that should be applied after rendering.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let output = renderer.frame(clear, time)?
    ///     .view_tree(&tree)
    ///     .present()?;
    ///
    /// // Apply platform cursor (one line of platform-specific code)
    /// lumina::platform::winit::apply_cursor(&window, output.cursor);
    /// ```
    ///
    /// # Errors
    /// Returns an error if rendering fails.
    pub fn present(mut self) -> Result<crate::api::PlatformOutput, RenderError> {
        let _span = tracing::trace_span!("Frame::present").entered();
        use crate::compositor::AutoBackdropRequest;

        // Load fallback fonts that finished fetching since the last frame,
        // before any shaping — this frame renders with the new coverage.
        #[cfg(all(target_arch = "wasm32", feature = "text"))]
        self.renderer.apply_arrived_fallback_fonts();

        // Begin profiler frame
        #[cfg(feature = "profiler")]
        {
            let frame_number = self.renderer.compositor.frame_number;
            self.renderer.compositor.profiler.begin_frame(frame_number);
        }

        #[cfg(feature = "profiler")]
        let prepare_start = web_time::Instant::now();

        // =================================================================
        // Invoke pre-render callbacks (foreign renderers encode GPU commands)
        // =================================================================
        let mut foreign_command_buffers: Vec<wgpu::CommandBuffer> = Vec::new();
        for callback in &mut self.renderer.pre_render_callbacks {
            if let Some(cmd_buf) = callback(&self.renderer.device, &self.renderer.queue) {
                foreign_command_buffers.push(cmd_buf);
            }
        }

        let mut encoder =
            self.renderer
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Renderer Frame Encoder"),
                });

        // Begin GPU timestamp profiling (resolves previous frame's queries if pending)
        #[cfg(feature = "gpu-profiler")]
        if let Some(ref mut timestamps) = self.renderer.compositor.gpu_timestamps {
            timestamps.begin_frame(&self.renderer.device, &self.renderer.queue);
        }

        // Drain any pushed developer-tool overlay into this frame. Done
        // before the quad selection below so the overlay joins whichever
        // source that picks, and taken (not copied) so it applies to exactly
        // one frame — a tool that stops pushing stops being drawn.
        #[cfg(feature = "devtools")]
        if let Some(overlay) = self.renderer.devtools_overlay.take() {
            if !overlay.quads.is_empty() {
                // A quads-only frame borrows its slice, so there is nothing to
                // extend: promote it to the owned accumulation first.
                if self.accumulated_quads.is_none() {
                    self.accumulated_quads = Some(self.quads.unwrap_or(&[]).to_vec());
                }
                if let Some(ref mut accumulated) = self.accumulated_quads {
                    accumulated.extend(overlay.quads);
                }
            }
            #[cfg(feature = "text")]
            if !overlay.text.is_empty() {
                self.renderer.compositor.queue_positioned_text(overlay.text);
            }
        }

        // Get effective quads: the accumulated scene if any tree/quads were
        // added, otherwise explicit quads from a quads-only frame.
        // Accumulated quads from multiple sources must be sorted by z-index
        let quads = if let Some(ref mut accumulated) = self.accumulated_quads {
            // Sort by z-index (stable sort preserves tree order for equal z values)
            accumulated.sort_by(|a, b| {
                a.position[2]
                    .partial_cmp(&b.position[2])
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            accumulated.as_slice()
        } else {
            self.quads.unwrap_or(&[])
        };

        // =================================================================
        // Automatic occlusion culling
        // =================================================================
        // Build opaque regions from quads and filter out fully occluded quads.
        // This is automatic - users don't need to manually track opaque regions.
        let quads: &[Quad] = if self.renderer.compositor.occlusion_culling_enabled() {
            // Clear tracker for this frame
            self.renderer.compositor.clear_occlusion();

            // Collect opaque quads and add them as opaque regions (front-to-back order)
            // We iterate in reverse since quads are sorted by z ascending (back-to-front)
            // but occlusion works front-to-back (high z occludes low z)
            if let Some(tracker) = self.renderer.compositor.occlusion_tracker_mut() {
                for quad in quads.iter().rev() {
                    if quad.is_opaque() {
                        let max_radius = quad.style.max_corner_radius();
                        if let Some(region) = OpaqueRegion::from_quad_bounds(
                            quad.position[0],
                            quad.position[1],
                            quad.size[0],
                            quad.size[1],
                            max_radius,
                            quad.position[2] as i32,
                        ) {
                            tracker.add_opaque(region);
                        }
                    }
                }
            }

            // Filter out fully occluded quads
            // Only allocate if we actually cull something
            let mut culled_any = false;
            for quad in quads.iter() {
                let bounds = Rect::new(
                    quad.position[0],
                    quad.position[1],
                    quad.size[0],
                    quad.size[1],
                );
                if !self
                    .renderer
                    .compositor
                    .is_layer_visible(&bounds, quad.position[2] as i32)
                {
                    culled_any = true;
                    break;
                }
            }

            if culled_any {
                // Allocate filtered list
                let filtered: Vec<Quad> = quads
                    .iter()
                    .filter(|quad| {
                        let bounds = Rect::new(
                            quad.position[0],
                            quad.position[1],
                            quad.size[0],
                            quad.size[1],
                        );
                        self.renderer
                            .compositor
                            .is_layer_visible(&bounds, quad.position[2] as i32)
                    })
                    .cloned()
                    .collect();
                self.filtered_quads = Some(filtered);
                self.filtered_quads.as_deref().unwrap_or(&[])
            } else {
                quads
            }
        } else {
            quads
        };

        // Resolve texture - prefer direct bind group, fall back to ID lookup
        // Note: Avoid closure to prevent borrow conflict with compositor
        let texture = if let Some(t) = self.texture {
            Some(t)
        } else if let Some(id) = self.texture_id {
            self.renderer.textures.bind_group(id)
        } else {
            None
        };

        // =================================================================
        // Render RTT trees to offscreen textures (Phase 5B)
        // =================================================================
        let rtt_composites: Vec<crate::compositor::RttComposite> = {
            use crate::compositor::RttComposite;

            let mut composites = Vec::with_capacity(self.rtt_trees.len());

            for rtt in std::mem::take(&mut self.rtt_trees) {
                // Render stored quads/text to offscreen texture
                let target_index = self.renderer.compositor.render_quads_and_text_to_texture(
                    &self.renderer.device,
                    &self.renderer.queue,
                    &mut encoder,
                    &rtt.quads,
                    &rtt.text,
                    rtt.bounds,
                    Some(&self.renderer.textures),
                )?;

                // Compute destination rect with transform applied
                let dest_rect = rtt.transform.apply_to_bounds(rtt.bounds);

                composites.push(RttComposite {
                    target_index,
                    dest_rect: [dest_rect.x, dest_rect.y, dest_rect.width, dest_rect.height],
                    opacity: rtt.transform.opacity,
                    corner_radii: [0.0; 4],
                    z_index: rtt.base_z,
                    // Content size is the original bounds dimensions (before transform)
                    // Used for calculating source UV rect in the blit shader
                    content_size: [rtt.bounds.width, rtt.bounds.height],
                });
            }

            composites
        };

        // Use internal cursor if none explicitly set (late-latching)
        let cursor = self.cursor.unwrap_or(&self.renderer.cursor);

        // Determine output target: HDR intermediate (when hdr enabled) or swapchain view.
        // When HDR is enabled, all compositor rendering goes to the Rgba16Float intermediate,
        // then a final blit copies to the sRGB swapchain surface.
        #[cfg(feature = "hdr")]
        let output_view = &self.renderer.hdr_intermediate.view;
        #[cfg(not(feature = "hdr"))]
        let output_view = &self.view;

        // Record prepare phase (quad sorting, occlusion culling, RTT rendering)
        #[cfg(feature = "profiler")]
        self.renderer
            .compositor
            .profiler
            .record_phase("prepare", prepare_start.elapsed());
        #[cfg(feature = "profiler")]
        let render_start = web_time::Instant::now();

        // Check if we're using clipped rendering (for Overflow::Hidden support)
        if let Some(ref mut groups) = self.clipped_groups {
            // Flatten fading subtrees to pooled textures first (their blits
            // are drawn inside render_clipped_quads); layers that don't get a
            // target fall back into `groups` premultiplied.
            let fade_composites = self.renderer.compositor.prepare_fade_composites(
                &self.renderer.device,
                &self.renderer.queue,
                &mut encoder,
                std::mem::take(&mut self.fade_layers),
                groups,
                Some(&self.renderer.textures),
            );

            // Use scissor-based clipped rendering
            let clear = crate::api::Color {
                r: self.clear_color.r as f32,
                g: self.clear_color.g as f32,
                b: self.clear_color.b as f32,
                a: self.clear_color.a as f32,
            };
            self.renderer.compositor.render_clipped_quads(
                &mut encoder,
                output_view,
                groups,
                Some(clear),
                self.time,
                Some(&self.renderer.textures),
                self.rebuild_counter,
                &self.scroll_containers,
                &fade_composites,
                &self.screen_composites,
                self.content_quiescent,
            )?;
        } else {
            // Collect foreign composites for z-ordered inline rendering
            let foreign_composites = self.renderer.collect_foreign_composites();

            // Use auto-backdrop rendering which automatically detects materials
            // with backdrop blur and handles them correctly
            self.renderer.compositor.render_with_auto_backdrop(
                &self.renderer.device,
                &self.renderer.queue,
                AutoBackdropRequest {
                    encoder: &mut encoder,
                    output: output_view,
                    quads,
                    clear_color: self.clear_color,
                    time: self.time,
                    texture,
                    textures: Some(&self.renderer.textures),
                    cursor: Some(cursor),
                    rtt_composites: if rtt_composites.is_empty() {
                        None
                    } else {
                        Some(&rtt_composites)
                    },
                    foreign_composites: if foreign_composites.is_empty() {
                        None
                    } else {
                        Some(&foreign_composites)
                    },
                },
            )?;
        }

        // Render extra text instances (e.g., IME preedit text)
        #[cfg(feature = "text")]
        if let Some(instances) = self.extra_text_instances {
            self.renderer.compositor.render_extra_text(
                &mut encoder,
                &self.renderer.device,
                &self.renderer.queue,
                output_view,
                instances,
            )?;
        }

        // HDR: bloom, then tone-map the Rgba16Float intermediate to the
        // swapchain surface. The hardware applies linear→sRGB gamma after.
        #[cfg(feature = "hdr")]
        self.renderer.hdr_resolve.encode(
            &mut encoder,
            &self.renderer.device,
            &self.renderer.hdr_intermediate,
            &self.view,
        );

        // Record render phase (compositor render calls)
        #[cfg(feature = "profiler")]
        self.renderer
            .compositor
            .profiler
            .record_phase("render", render_start.elapsed());
        #[cfg(feature = "profiler")]
        let submit_start = web_time::Instant::now();

        // A pending screenshot copies the finished frame out of the
        // swapchain in this same submission, after every draw above.
        let screenshot = if self.renderer.screenshot_pending {
            self.renderer.screenshot_pending = false;
            Some(
                self.renderer
                    .begin_screenshot(&mut encoder, &self.output.texture),
            )
        } else {
            None
        };

        // Submit and present
        // Include foreign command buffers before Lumina's encoder so foreign
        // content is ready before compositing reads it.
        foreign_command_buffers.push(encoder.finish());
        self.renderer.queue.submit(foreign_command_buffers);
        self.renderer.queue.present(self.output);

        if let Some(begun) = screenshot {
            self.renderer.screenshot_result =
                Some(begun.and_then(|readback| self.renderer.finish_screenshot(readback)));
        }

        #[cfg(feature = "gpu-profiler")]
        if let Some(ref mut timestamps) = self.renderer.compositor.gpu_timestamps {
            timestamps.after_submit();
        }

        // Record submit phase and finalize profiler frame
        #[cfg(feature = "profiler")]
        {
            self.renderer
                .compositor
                .profiler
                .record_phase("submit", submit_start.elapsed());
            let stats = self.renderer.compositor.render_stats();
            let snapshot = crate::compositor::FrameSnapshot {
                #[cfg(feature = "gpu-profiler")]
                gpu_timing: self.renderer.compositor.gpu_frame_timing(),
                quad_count: stats.quad_count,
                text_region_count: stats.text_region_count,
                draw_call_count: stats.draw_call_count,
                render_target_count: stats.render_target_count,
                delta_upload: self.renderer.compositor.delta_upload_stats(),
                #[cfg(feature = "text")]
                text_cache: Some(self.renderer.compositor.text_cache_stats()),
                damage_region_count: 0,
                damage_area_fraction: 0.0,
            };
            self.renderer.compositor.profiler.end_frame(snapshot);
        }

        // Reset RTT target pool for next frame
        self.renderer.compositor.reset_view_tree_targets();

        // Build platform output
        let cursor = self.platform_cursor;
        // Shaping ran during this frame's render; codepoints that hit
        // `.notdef` are now recorded — turn them into slice fetches.
        #[cfg(all(target_arch = "wasm32", feature = "text"))]
        self.renderer.request_missing_font_coverage();

        let ime = self.platform_ime.take();

        let ime_allowed = ime.is_some();

        // The caret rect recorded by this frame's edit-decoration pass is the
        // freshest anchor available — publish it while IME input is active.
        let ime_cursor_rect = if ime_allowed {
            self.renderer.compositor.ime_caret_rect()
        } else {
            None
        };

        Ok(crate::api::PlatformOutput {
            cursor,
            ime_allowed,
            ime_cursor_rect,
            ime_content_type: ime.as_ref().and_then(|i| i.content_type),
            // A summon rides the output of the press that asked for it.
            ime_summon: false,
            ime_surrounding_text: ime.and_then(|i| i.surrounding_text),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_mode_to_wgpu() {
        assert_eq!(
            PresentationMode::Vsync.to_wgpu(),
            wgpu::PresentMode::AutoVsync
        );
        assert_eq!(
            PresentationMode::Mailbox.to_wgpu(),
            wgpu::PresentMode::Mailbox
        );
        assert_eq!(
            PresentationMode::Immediate.to_wgpu(),
            wgpu::PresentMode::Immediate
        );
        assert_eq!(
            PresentationMode::FifoRelaxed.to_wgpu(),
            wgpu::PresentMode::FifoRelaxed
        );
    }

    #[test]
    fn presentation_mode_default_is_mailbox() {
        assert_eq!(PresentationMode::default(), PresentationMode::Mailbox);
    }

    #[test]
    fn surface_acquire_failures_are_matchable_without_strings() {
        // Apps react to acquisition failures by matching the typed payload;
        // each wgpu failure case must stay a distinct value.
        let failures = [
            SurfaceFailure::Timeout,
            SurfaceFailure::Outdated,
            SurfaceFailure::Lost,
            SurfaceFailure::Validation,
        ];
        for (i, a) in failures.iter().enumerate() {
            for b in &failures[i + 1..] {
                assert_ne!(a, b);
            }
        }
        let err = RenderError::SurfaceAcquire(SurfaceFailure::Lost);
        assert!(matches!(
            err,
            RenderError::SurfaceAcquire(SurfaceFailure::Lost)
        ));
    }

    #[test]
    fn surface_failure_validation_message_names_device_loss() {
        // Persistent Validation failures were a black screen with no hint of
        // the real cause; the message must surface the device-lost suspicion
        // and how to see the underlying error.
        let msg = RenderError::SurfaceAcquire(SurfaceFailure::Validation).to_string();
        assert!(msg.contains("device is likely lost"), "got: {msg}");
        assert!(msg.contains("RUST_LOG=wgpu_hal=warn"), "got: {msg}");
    }

    #[test]
    fn presentation_mode_select_best_when_supported() {
        // When the desired mode is supported, it should be selected
        let caps = wgpu::SurfaceCapabilities {
            present_modes: vec![
                wgpu::PresentMode::Fifo,
                wgpu::PresentMode::Mailbox,
                wgpu::PresentMode::Immediate,
            ],
            formats: vec![wgpu::TextureFormat::Bgra8UnormSrgb],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format_capabilities: vec![],
        };

        assert_eq!(
            PresentationMode::Mailbox.select_best(&caps),
            wgpu::PresentMode::Mailbox
        );
        assert_eq!(
            PresentationMode::Immediate.select_best(&caps),
            wgpu::PresentMode::Immediate
        );
    }

    #[test]
    fn presentation_mode_mailbox_fallback() {
        // Mailbox falls back to FifoRelaxed, then Fifo
        let caps_fifo_relaxed = wgpu::SurfaceCapabilities {
            present_modes: vec![wgpu::PresentMode::Fifo, wgpu::PresentMode::FifoRelaxed],
            formats: vec![wgpu::TextureFormat::Bgra8UnormSrgb],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format_capabilities: vec![],
        };

        assert_eq!(
            PresentationMode::Mailbox.select_best(&caps_fifo_relaxed),
            wgpu::PresentMode::FifoRelaxed
        );

        let caps_fifo_only = wgpu::SurfaceCapabilities {
            present_modes: vec![wgpu::PresentMode::Fifo],
            formats: vec![wgpu::TextureFormat::Bgra8UnormSrgb],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format_capabilities: vec![],
        };

        assert_eq!(
            PresentationMode::Mailbox.select_best(&caps_fifo_only),
            wgpu::PresentMode::Fifo
        );
    }

    #[test]
    fn presentation_mode_immediate_fallback() {
        // Immediate falls back to Mailbox, then Fifo
        let caps_mailbox = wgpu::SurfaceCapabilities {
            present_modes: vec![wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox],
            formats: vec![wgpu::TextureFormat::Bgra8UnormSrgb],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format_capabilities: vec![],
        };

        assert_eq!(
            PresentationMode::Immediate.select_best(&caps_mailbox),
            wgpu::PresentMode::Mailbox
        );

        let caps_fifo_only = wgpu::SurfaceCapabilities {
            present_modes: vec![wgpu::PresentMode::Fifo],
            formats: vec![wgpu::TextureFormat::Bgra8UnormSrgb],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format_capabilities: vec![],
        };

        assert_eq!(
            PresentationMode::Immediate.select_best(&caps_fifo_only),
            wgpu::PresentMode::Fifo
        );
    }

    #[test]
    fn presentation_mode_fifo_relaxed_fallback() {
        // FifoRelaxed falls back to Fifo
        let caps = wgpu::SurfaceCapabilities {
            present_modes: vec![wgpu::PresentMode::Fifo],
            formats: vec![wgpu::TextureFormat::Bgra8UnormSrgb],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format_capabilities: vec![],
        };

        assert_eq!(
            PresentationMode::FifoRelaxed.select_best(&caps),
            wgpu::PresentMode::Fifo
        );
    }

    #[test]
    fn presentation_mode_vsync_always_to_fifo() {
        // Vsync always selects Fifo as fallback
        let caps = wgpu::SurfaceCapabilities {
            present_modes: vec![wgpu::PresentMode::Fifo],
            formats: vec![wgpu::TextureFormat::Bgra8UnormSrgb],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format_capabilities: vec![],
        };

        assert_eq!(
            PresentationMode::Vsync.select_best(&caps),
            wgpu::PresentMode::Fifo
        );
    }

    #[test]
    fn presentation_mode_equality() {
        assert_eq!(PresentationMode::Vsync, PresentationMode::Vsync);
        assert_ne!(PresentationMode::Vsync, PresentationMode::Mailbox);
        assert_ne!(PresentationMode::Immediate, PresentationMode::FifoRelaxed);
    }

    #[test]
    fn presentation_mode_clone() {
        let mode = PresentationMode::Mailbox;
        let cloned = mode;
        assert_eq!(mode, cloned);
    }

    #[test]
    fn presentation_mode_debug() {
        let debug_str = format!("{:?}", PresentationMode::Vsync);
        assert!(debug_str.contains("Vsync"));

        let debug_str = format!("{:?}", PresentationMode::Mailbox);
        assert!(debug_str.contains("Mailbox"));
    }

    #[test]
    fn render_error_display() {
        let err = RenderError::AdapterRequest;
        let msg = format!("{}", err);
        assert!(msg.contains("adapter"));

        let err = RenderError::Compositor(CompositorError::NotInitialized);
        let msg = format!("{}", err);
        assert!(msg.contains("compositor"));
    }

    #[test]
    fn render_error_from_compositor_error() {
        let compositor_err = CompositorError::NotInitialized;
        let render_err: RenderError = compositor_err.into();
        assert!(matches!(render_err, RenderError::Compositor(_)));
    }
}
