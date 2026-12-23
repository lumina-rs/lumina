//! Host-window backend trait for embedding Lumina in non-winit hosts.
//!
//! Game engines, audio plugin hosts (VST3/CLAP), custom display shells, and
//! foreign `raw-window-handle` environments often own their own native window
//! and event loop. Implementing [`PlatformBackend`] connects that host window
//! to [`Renderer`](crate::backend::Renderer) so cursor changes, IME activation
//! and candidate-window placement, resize negotiation, screen origin queries,
//! and redraw wakeups work through the same driver seam as owned winit windows.
//!
//! # Contract
//!
//! Every optional capability defaults to reporting non-support rather than
//! silently swallowing requests:
//! - [`PlatformBackend::position`] returns `None` until implemented.
//! - [`PlatformBackend::request_inner_size`] returns `false` until implemented.
//! - [`PlatformBackend::apply_platform_output`] returns
//!   [`PlatformOutputReport::UNSUPPORTED`] until implemented; the driver logs a
//!   one-time warning if the application requests cursor or IME changes the host
//!   did not apply.
//! - [`PlatformBackend::capabilities`] reports upfront what the host supports
//!   (queryable via [`Renderer::platform_capabilities`](crate::backend::Renderer::platform_capabilities)).
//!
//! # Example
//!
//! ```ignore
//! use lumina::{PlatformBackend, PlatformCapabilities, PlatformOutput, PlatformOutputReport};
//!
//! struct PluginWindowBackend {
//!     // Host handle (baseview, raw NSView/HWND, etc.)
//! }
//!
//! impl PlatformBackend for PluginWindowBackend {
//!     fn size(&self) -> (u32, u32) { (800, 600) }
//!     fn scale_factor(&self) -> f64 { 2.0 }
//!     fn request_redraw(&self) { /* wake host loop */ }
//!
//!     fn capabilities(&self) -> PlatformCapabilities {
//!         PlatformCapabilities::none().with_cursor(true).with_resize(true)
//!     }
//!
//!     fn request_inner_size(&self, width: f32, height: f32) -> bool {
//!         // Negotiate plugin editor resize with the DAW host.
//!         true
//!     }
//!
//!     fn apply_platform_output(&mut self, output: &PlatformOutput) -> PlatformOutputReport {
//!         // Apply output.cursor to the host view.
//!         PlatformOutputReport::CURSOR_ONLY
//!     }
//! }
//! ```

use thiserror::Error;

use crate::api::PlatformOutput;
use crate::backend::RedrawWaker;

/// Errors returned by a [`PlatformBackend`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PlatformError {
    /// Failed to create a [`wgpu::Surface`] from the host window.
    #[error("failed to create surface: {0}")]
    SurfaceCreation(String),

    /// The host backend does not implement the requested operation.
    #[error("platform backend does not support `{0}`")]
    Unsupported(&'static str),

    /// The host window or surface has been destroyed.
    #[error("host window destroyed")]
    WindowDestroyed,

    /// Host-specific platform error.
    #[error("platform backend error: {0}")]
    Platform(String),
}

/// Capabilities supported by a window driver or [`PlatformBackend`].
///
/// Returned by [`PlatformBackend::capabilities`] and
/// [`Renderer::platform_capabilities`](crate::backend::Renderer::platform_capabilities)
/// so callers and diagnostics can observe which window-system integrations are
/// wired for the active surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct PlatformCapabilities {
    /// Applies cursor icon changes from [`PlatformOutput::cursor`].
    pub cursor: bool,
    /// Applies IME activation and candidate-window positioning.
    pub ime: bool,
    /// Accepts resize requests via [`PlatformBackend::request_inner_size`].
    pub resize: bool,
    /// Reports screen-space content origin via [`PlatformBackend::position`].
    pub position: bool,
    /// Bridges the accessibility tree to an OS screen reader.
    pub accessibility: bool,
}

impl PlatformCapabilities {
    /// No optional capabilities supported.
    pub const fn none() -> Self {
        Self {
            cursor: false,
            ime: false,
            resize: false,
            position: false,
            accessibility: false,
        }
    }

    /// All capabilities supported.
    pub const fn all() -> Self {
        Self {
            cursor: true,
            ime: true,
            resize: true,
            position: true,
            accessibility: true,
        }
    }

    /// Sets [`Self::cursor`].
    #[must_use]
    pub const fn with_cursor(mut self, supported: bool) -> Self {
        self.cursor = supported;
        self
    }

    /// Sets [`Self::ime`].
    #[must_use]
    pub const fn with_ime(mut self, supported: bool) -> Self {
        self.ime = supported;
        self
    }

    /// Sets [`Self::resize`].
    #[must_use]
    pub const fn with_resize(mut self, supported: bool) -> Self {
        self.resize = supported;
        self
    }

    /// Sets [`Self::position`].
    #[must_use]
    pub const fn with_position(mut self, supported: bool) -> Self {
        self.position = supported;
        self
    }

    /// Sets [`Self::accessibility`].
    #[must_use]
    pub const fn with_accessibility(mut self, supported: bool) -> Self {
        self.accessibility = supported;
        self
    }
}

/// Reports which fields of a [`PlatformOutput`] were actually applied by a
/// [`PlatformBackend`].
///
/// Returning `false` for a capability lets Lumina warn loudly once when an
/// application depends on an unwired host feature rather than dropping requests
/// silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct PlatformOutputReport {
    /// Whether cursor icon updates were applied by the host.
    pub cursor_applied: bool,
    /// Whether IME activation and caret-rect updates were applied by the host.
    pub ime_applied: bool,
}

impl PlatformOutputReport {
    /// Neither cursor nor IME updates were applied.
    pub const UNSUPPORTED: Self = Self {
        cursor_applied: false,
        ime_applied: false,
    };

    /// Cursor updates were applied; IME updates were not.
    pub const CURSOR_ONLY: Self = Self {
        cursor_applied: true,
        ime_applied: false,
    };

    /// Both cursor and IME updates were applied.
    pub const FULL: Self = Self {
        cursor_applied: true,
        ime_applied: true,
    };

    /// Sets [`Self::cursor_applied`].
    #[must_use]
    pub const fn with_cursor(mut self, applied: bool) -> Self {
        self.cursor_applied = applied;
        self
    }

    /// Sets [`Self::ime_applied`].
    #[must_use]
    pub const fn with_ime(mut self, applied: bool) -> Self {
        self.ime_applied = applied;
        self
    }
}

/// Host window integration seam for embedding [`Renderer`](crate::backend::Renderer)
/// inside a non-winit window or native surface.
///
/// Hosts that own their own event loop and native window implement this trait
/// and attach it via
/// [`Renderer::set_platform_backend`](crate::backend::Renderer::set_platform_backend)
/// or create the renderer directly via
/// [`Renderer::with_platform_backend`](crate::backend::Renderer::with_platform_backend).
pub trait PlatformBackend {
    /// Current content-area size in physical pixels `(width, height)`.
    fn size(&self) -> (u32, u32);

    /// Display scale factor (`physical_px / logical_px`). Defaults to `1.0`.
    fn scale_factor(&self) -> f64 {
        1.0
    }

    /// Requests that the host schedule another rendered frame.
    fn request_redraw(&self);

    /// Creates a [`wgpu::Surface`] targeting this host window.
    ///
    /// Required by
    /// [`Renderer::with_platform_backend`](crate::backend::Renderer::with_platform_backend)
    /// and
    /// [`Renderer::with_platform_backend_and_config`](crate::backend::Renderer::with_platform_backend_and_config).
    /// Hosts that construct the renderer via [`Renderer::new`](crate::backend::Renderer::new)
    /// and then call [`Renderer::set_platform_backend`](crate::backend::Renderer::set_platform_backend)
    /// may leave the default implementation in place.
    fn create_surface(
        &self,
        _instance: &wgpu::Instance,
    ) -> Result<wgpu::Surface<'static>, PlatformError> {
        Err(PlatformError::Unsupported("create_surface"))
    }

    /// Content-area top-left origin in physical screen coordinates, if the host
    /// exposes window positioning.
    fn position(&self) -> Option<(i32, i32)> {
        None
    }

    /// Requests a new content-area size in logical pixels.
    ///
    /// Returns `true` if the host accepted or forwarded the resize request
    /// (for example, negotiating a new editor size with a DAW host), or `false`
    /// if the host does not support programmatic resize or rejected the request.
    fn request_inner_size(&self, _width: f32, _height: f32) -> bool {
        false
    }

    /// Applies cursor and IME state produced by a frame or input dispatch.
    ///
    /// The driver edge-detects changes before calling this method, so it is
    /// only invoked when cursor or IME state actually changes.
    fn apply_platform_output(&mut self, _output: &PlatformOutput) -> PlatformOutputReport {
        PlatformOutputReport::UNSUPPORTED
    }

    /// Shows or hides the host cursor. Returns `true` if applied.
    fn set_cursor_visible(&mut self, _visible: bool) -> bool {
        false
    }

    /// Sets the host window title. Returns `true` if applied.
    fn set_title(&mut self, _title: &str) -> bool {
        false
    }

    /// Optional thread-safe redraw waker for asynchronous background work such
    /// as off-thread image decoding.
    ///
    /// When `None`, background tasks cannot wake the host loop directly and
    /// rely on the host's own frame polling or explicit redraw scheduling.
    fn redraw_waker(&self) -> Option<RedrawWaker> {
        None
    }

    /// Reports whether the host window/surface is still valid.
    fn is_valid(&self) -> bool {
        true
    }

    /// Reports whether the host window is currently inside an interactive
    /// live-resize drag (for example, macOS `NSWindow.inLiveResize`).
    fn is_in_live_resize(&self) -> bool {
        false
    }

    /// Toggles transactional surface presentation (macOS
    /// `CAMetalLayer.presentsWithTransaction`) during interactive live resize.
    ///
    /// Returns `true` if the host applied the requested mode.
    fn set_transactional_present(&mut self, _enabled: bool) -> bool {
        false
    }

    /// Declares which optional window-system capabilities this backend wires.
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MinimalBackend;

    impl PlatformBackend for MinimalBackend {
        fn size(&self) -> (u32, u32) {
            (640, 480)
        }

        fn request_redraw(&self) {}
    }

    #[test]
    fn default_methods_report_non_support_honestly() {
        let mut backend = MinimalBackend;
        assert_eq!(backend.size(), (640, 480));
        assert_eq!(backend.scale_factor(), 1.0);
        assert_eq!(backend.position(), None);
        assert!(!backend.request_inner_size(800.0, 600.0));
        assert_eq!(
            backend.apply_platform_output(&PlatformOutput::default()),
            PlatformOutputReport::UNSUPPORTED
        );
        assert!(!backend.set_cursor_visible(false));
        assert!(!backend.set_title("Title"));
        assert!(backend.redraw_waker().is_none());
        assert!(!backend.is_in_live_resize());
        assert!(!backend.set_transactional_present(true));
        assert!(backend.is_valid());
        assert_eq!(backend.capabilities(), PlatformCapabilities::none());
    }

    #[test]
    fn capabilities_builder_sets_individual_flags() {
        let caps = PlatformCapabilities::none()
            .with_cursor(true)
            .with_ime(true)
            .with_resize(true)
            .with_position(true)
            .with_accessibility(true);
        assert_eq!(caps, PlatformCapabilities::all());
    }

    #[test]
    fn output_report_presets_and_builders() {
        assert_eq!(
            PlatformOutputReport::UNSUPPORTED.with_cursor(true),
            PlatformOutputReport::CURSOR_ONLY
        );
        assert_eq!(
            PlatformOutputReport::CURSOR_ONLY.with_ime(true),
            PlatformOutputReport::FULL
        );
    }
}
