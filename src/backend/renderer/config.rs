//! Configuration and error types for [`Renderer`](super::Renderer).

use thiserror::Error;

use crate::compositor::CompositorError;

/// Reason a surface texture acquisition failed.
///
/// Mirrors the failure variants of [`wgpu::Surface::get_current_texture`] so
/// applications can react to each case without matching on error strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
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
#[non_exhaustive]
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
    /// Surface has been released via [`Renderer::release_surface`](super::Renderer::release_surface)
    /// and no new surface is attached yet.
    ///
    /// Not an error during background/suspend — skip rendering until
    /// [`Renderer::resume_surface`](super::Renderer::resume_surface) or
    /// [`Renderer::resume_window`](super::Renderer::resume_window) attaches a
    /// new surface.
    #[error("surface detached (call resume_surface before rendering)")]
    SurfaceDetached,
    /// Failed to create surface
    #[error("failed to create surface: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    /// The resumed surface does not support the texture format the renderer's
    /// pipelines were compiled for.
    #[error("resumed surface does not support required format {expected:?}")]
    IncompatibleSurfaceFormat {
        /// Render target format the compositor's pipelines were compiled for.
        expected: wgpu::TextureFormat,
    },
    /// Attempted to attach a presentation surface to an offscreen/headless
    /// renderer created via [`Renderer::new_headless`](super::Renderer::new_headless).
    #[error("cannot attach a window surface to an offscreen renderer")]
    OffscreenSurface,
    /// Compositor error
    #[error("compositor error: {0}")]
    Compositor(#[from] CompositorError),
    /// Failed to create window
    #[error("failed to create window: {0}")]
    WindowCreation(#[from] winit::error::OsError),
    /// Host platform backend error
    #[error("platform backend error: {0}")]
    Platform(#[from] crate::backend::PlatformError),
}

/// Presentation mode for frame display.
///
/// Different modes trade off between latency, tearing, and frame pacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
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

/// Configuration for creating a [`Renderer`](super::Renderer).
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
#[non_exhaustive]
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
    /// Increase for apps with many font sizes or large character sets. Clamped
    /// to the device's 2D texture limit.
    pub glyph_atlas_max_size: Option<u32>,
    /// Maximum SDF atlas size for auto-growth. Default: 4096. Clamped to the
    /// device's 2D texture limit.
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
    /// Whether raster glyphs are fitted to the pixel grid; `None` is
    /// [`GlyphHinting::platform`](crate::text::GlyphHinting::platform), what
    /// the platform's own text does. See [`GlyphHinting`](crate::text::GlyphHinting)
    /// for what each setting trades.
    #[cfg(feature = "text")]
    pub glyph_hinting: Option<crate::text::GlyphHinting>,
    /// Whether glyphs are drawn heavier than their outlines; `None` is
    /// [`GlyphDilation::platform`](crate::text::GlyphDilation::platform),
    /// what the platform's own text does: on macOS, the thickening it calls
    /// font smoothing.
    #[cfg(feature = "text")]
    pub glyph_dilation: Option<crate::text::GlyphDilation>,
    /// Request a transparent window surface so alpha values below `1.0` let
    /// the desktop or HTML page show through. Default: `false`.
    ///
    /// Selects `CompositeAlphaMode::PreMultiplied` when advertised by the
    /// surface (native on macOS Metal, Wayland, X11, and WebGPU), falling back
    /// to `PostMultiplied` (un-premultiplied in the final pass) or `Inherit`,
    /// and logging a warning if the surface only supports `Opaque`.
    ///
    /// On desktop, the OS window must also be created with transparency enabled
    /// (for example via `AppLoop::transparent` or `winit`'s
    /// `WindowAttributes::with_transparent(true)`). Behind-window OS blur
    /// effects (vibrancy) are not enabled automatically.
    pub transparent: bool,
    /// Platform contrast curve applied to monochrome glyph coverage; `None` is
    /// [`GlyphContrast::platform`](crate::text::GlyphContrast::platform), what
    /// the platform's own text does: on Windows, DirectWrite's grayscale
    /// contrast boost and gamma-1.8 curve.
    #[cfg(feature = "text")]
    pub glyph_contrast: Option<crate::text::GlyphContrast>,
    /// Output color gamut to negotiate for the window swapchain. Default:
    /// [`ColorGamut::Srgb`](crate::ColorGamut::Srgb) (direct sRGB rendering,
    /// zero extra passes).
    ///
    /// Set to [`ColorGamut::DisplayP3`](crate::ColorGamut::DisplayP3) to
    /// negotiate a wide-gamut SDR swapchain on Metal, Vulkan/Wayland, DX12
    /// (via P3-clamped scRGB), and WebGPU without enabling the `hdr` feature.
    /// Wide-gamut surfaces always composite in linear extended sRGB
    /// (`Rgba16Float`), falling back cleanly to sRGB on sRGB-only surfaces.
    pub color_gamut: crate::api::ColorGamut,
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

    /// Sets whether raster glyphs are fitted to the pixel grid (see
    /// [`RendererConfig::glyph_hinting`]).
    #[cfg(feature = "text")]
    #[must_use]
    pub fn with_glyph_hinting(mut self, hinting: crate::text::GlyphHinting) -> Self {
        self.glyph_hinting = Some(hinting);
        self
    }

    /// Sets whether glyphs are drawn heavier than their outlines (see
    /// [`RendererConfig::glyph_dilation`]).
    #[cfg(feature = "text")]
    #[must_use]
    pub fn with_glyph_dilation(mut self, dilation: crate::text::GlyphDilation) -> Self {
        self.glyph_dilation = Some(dilation);
        self
    }

    /// Enables or disables transparent window compositing (see
    /// [`RendererConfig::transparent`]).
    #[must_use]
    pub fn with_transparent(mut self, transparent: bool) -> Self {
        self.transparent = transparent;
        self
    }

    /// Sets the platform contrast curve applied to monochrome glyph coverage
    /// (see [`RendererConfig::glyph_contrast`]).
    #[cfg(feature = "text")]
    #[must_use]
    pub fn with_glyph_contrast(mut self, contrast: crate::text::GlyphContrast) -> Self {
        self.glyph_contrast = Some(contrast);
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

    /// Sets the requested output color gamut (see [`RendererConfig::color_gamut`]).
    #[must_use]
    pub fn with_color_gamut(mut self, gamut: crate::api::ColorGamut) -> Self {
        self.color_gamut = gamut;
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

/// Selects the swapchain [`wgpu::CompositeAlphaMode`] for an opaque or
/// transparent surface from `supported` (as returned by
/// `Surface::get_capabilities`).
///
/// - When `transparent` is `false`, prefers `Opaque`, then `Auto`, then the
///   first supported mode.
/// - When `transparent` is `true`, prefers `PreMultiplied` (native on macOS
///   Metal via `wgpu 31`, Wayland, X11, and WebGPU), then `PostMultiplied`
///   (un-premultiplied in the final blit/tonemap pass), then `Inherit`, falling
///   back to `supported[0]` with a warning if the surface only advertises
///   `Opaque`.
pub(crate) fn select_alpha_mode(
    supported: &[wgpu::CompositeAlphaMode],
    transparent: bool,
) -> wgpu::CompositeAlphaMode {
    use wgpu::CompositeAlphaMode as M;
    if supported.is_empty() {
        return M::Opaque;
    }
    let preference: &[M] = if transparent {
        &[M::PreMultiplied, M::PostMultiplied, M::Inherit]
    } else {
        &[M::Opaque, M::Auto]
    };
    for &wanted in preference {
        if supported.contains(&wanted) {
            return wanted;
        }
    }
    let fallback = supported[0];
    if transparent {
        tracing::warn!(
            ?supported,
            chosen = ?fallback,
            "transparent surface requested, but surface advertised no transparent CompositeAlphaMode"
        );
    }
    fallback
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

        assert!(
            RenderError::SurfaceDetached
                .to_string()
                .contains("detached")
        );
        assert!(
            RenderError::IncompatibleSurfaceFormat {
                expected: wgpu::TextureFormat::Bgra8UnormSrgb,
            }
            .to_string()
            .contains("Bgra8UnormSrgb")
        );
        assert!(
            RenderError::OffscreenSurface
                .to_string()
                .contains("offscreen")
        );
    }

    #[test]
    fn render_error_from_compositor_error() {
        let compositor_err = CompositorError::NotInitialized;
        let render_err: RenderError = compositor_err.into();
        assert!(matches!(render_err, RenderError::Compositor(_)));
    }

    #[test]
    fn select_alpha_mode_opaque_and_transparent_preferences() {
        use wgpu::CompositeAlphaMode as M;

        // Metal on wgpu 31 / Wayland / WebGPU: [Opaque, PreMultiplied]
        let metal_caps = [M::Opaque, M::PreMultiplied];
        assert_eq!(select_alpha_mode(&metal_caps, false), M::Opaque);
        assert_eq!(select_alpha_mode(&metal_caps, true), M::PreMultiplied);

        // Backend advertising both PreMultiplied and PostMultiplied prefers PreMultiplied
        let both_caps = [M::Opaque, M::PostMultiplied, M::PreMultiplied];
        assert_eq!(select_alpha_mode(&both_caps, true), M::PreMultiplied);

        // Backend advertising only PostMultiplied falls back cleanly to PostMultiplied
        let post_only = [M::Opaque, M::PostMultiplied];
        assert_eq!(select_alpha_mode(&post_only, true), M::PostMultiplied);

        // Inherit fallback when neither Pre nor Post is advertised
        let inherit_only = [M::Opaque, M::Inherit];
        assert_eq!(select_alpha_mode(&inherit_only, true), M::Inherit);

        // Opaque-only surface degrades cleanly to Opaque
        let opaque_only = [M::Opaque];
        assert_eq!(select_alpha_mode(&opaque_only, true), M::Opaque);

        // Empty list stays safe
        assert_eq!(select_alpha_mode(&[], false), M::Opaque);
        assert_eq!(select_alpha_mode(&[], true), M::Opaque);
    }

    #[test]
    fn renderer_config_with_transparent_sets_flag() {
        let cfg = RendererConfig::default();
        assert!(!cfg.transparent);
        let cfg = cfg.with_transparent(true);
        assert!(cfg.transparent);
    }

    #[test]
    fn renderer_config_with_color_gamut_sets_gamut() {
        let cfg = RendererConfig::default();
        assert_eq!(cfg.color_gamut, crate::api::ColorGamut::Srgb);
        let cfg = cfg.with_color_gamut(crate::api::ColorGamut::DisplayP3);
        assert_eq!(cfg.color_gamut, crate::api::ColorGamut::DisplayP3);
    }
}
