//! Platform backend trait for external platform integrations.
//!
//! This module provides the [`PlatformBackend`] trait that external crates can
//! implement to add support for new platforms (e.g., Redox/Orbital, custom
//! embedded systems, game engine integrations).
//!
//! # Why This Exists
//!
//! Lumina uses winit for cross-platform windowing, but some platforms either:
//! - Aren't supported by winit (e.g., Redox OS with Orbital)
//! - Require custom integration (e.g., game engine overlays)
//! - Need direct hardware access (e.g., embedded systems without a display server)
//!
//! The `PlatformBackend` trait allows external crates to implement platform
//! support with the same performance as in-tree backends by providing direct
//! access to wgpu surfaces and textures.
//!
//! # Example: External Platform Crate
//!
//! ```rust,ignore
//! // In an external platform crate (this one targets Redox's Orbital)
//! use lumina::backend::{PlatformBackend, PlatformError, PlatformEvent};
//!
//! pub struct OrbitalBackend {
//!     window: orbital::Window,
//!     surface: wgpu::Surface<'static>,
//! }
//!
//! impl PlatformBackend for OrbitalBackend {
//!     fn create_surface(
//!         &self,
//!         instance: &wgpu::Instance,
//!     ) -> Result<wgpu::Surface<'static>, PlatformError> {
//!         // Create wgpu surface from Orbital window
//!         // ...
//!     }
//!
//!     fn size(&self) -> (u32, u32) {
//!         (self.window.width(), self.window.height())
//!     }
//!
//!     fn poll_events(&mut self) -> Vec<PlatformEvent> {
//!         // Convert Orbital events to PlatformEvents
//!         // ...
//!     }
//!
//!     fn request_redraw(&mut self) {
//!         self.window.request_redraw();
//!     }
//! }
//! ```
//!
//! # Performance
//!
//! Implementing this trait gives external platforms the same zero-copy rendering
//! performance as built-in backends. The trait provides direct access to wgpu
//! primitives, avoiding the CPU-side buffer copies that would be required when
//! using the headless renderer.

use std::fmt;
use thiserror::Error;

/// Errors that can occur in platform backends.
#[derive(Debug, Error)]
pub enum PlatformError {
    /// Failed to create a wgpu surface.
    #[error("failed to create surface: {0}")]
    SurfaceCreation(String),

    /// Failed to present a frame.
    #[error("failed to present frame: {0}")]
    Present(String),

    /// The platform connection was lost.
    #[error("platform connection lost: {0}")]
    ConnectionLost(String),

    /// The window/surface was destroyed.
    #[error("window destroyed")]
    WindowDestroyed,

    /// Platform-specific error.
    #[error("platform error: {0}")]
    Platform(String),
}

/// Platform-agnostic input event.
///
/// External backends convert their native events to these common types,
/// which can then be processed by Lumina's event handling system.
#[derive(Debug, Clone)]
pub enum PlatformEvent {
    /// Window resize event.
    Resized {
        /// New width in physical pixels.
        width: u32,
        /// New height in physical pixels.
        height: u32,
    },

    /// Window close requested.
    CloseRequested,

    /// Window gained focus.
    Focused,

    /// Window lost focus.
    Unfocused,

    /// Pointer (mouse/touch) moved.
    PointerMoved {
        /// X position in logical pixels.
        x: f32,
        /// Y position in logical pixels.
        y: f32,
    },

    /// Pointer button pressed.
    PointerPressed {
        /// X position in logical pixels.
        x: f32,
        /// Y position in logical pixels.
        y: f32,
        /// Button identifier (0 = primary, 1 = secondary, 2 = middle).
        button: u8,
    },

    /// Pointer button released.
    PointerReleased {
        /// X position in logical pixels.
        x: f32,
        /// Y position in logical pixels.
        y: f32,
        /// Button identifier.
        button: u8,
    },

    /// Scroll wheel event.
    Scroll {
        /// Horizontal scroll delta.
        delta_x: f32,
        /// Vertical scroll delta.
        delta_y: f32,
    },

    /// Key pressed.
    KeyPressed {
        /// Platform-independent key code.
        key: PlatformKey,
        /// Modifier keys held.
        modifiers: PlatformModifiers,
    },

    /// Key released.
    KeyReleased {
        /// Platform-independent key code.
        key: PlatformKey,
        /// Modifier keys held.
        modifiers: PlatformModifiers,
    },

    /// Text input (for typing).
    TextInput {
        /// The text that was input.
        text: String,
    },

    /// Redraw requested.
    RedrawRequested,
}

/// Platform-independent key codes.
///
/// This is a subset of common keys. Platform backends should map their
/// native key codes to these values where possible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlatformKey {
    /// Letter A.
    A,
    /// Letter B.
    B,
    /// Letter C.
    C,
    /// Letter D.
    D,
    /// Letter E.
    E,
    /// Letter F.
    F,
    /// Letter G.
    G,
    /// Letter H.
    H,
    /// Letter I.
    I,
    /// Letter J.
    J,
    /// Letter K.
    K,
    /// Letter L.
    L,
    /// Letter M.
    M,
    /// Letter N.
    N,
    /// Letter O.
    O,
    /// Letter P.
    P,
    /// Letter Q.
    Q,
    /// Letter R.
    R,
    /// Letter S.
    S,
    /// Letter T.
    T,
    /// Letter U.
    U,
    /// Letter V.
    V,
    /// Letter W.
    W,
    /// Letter X.
    X,
    /// Letter Y.
    Y,
    /// Letter Z.
    Z,

    /// Digit 0.
    Key0,
    /// Digit 1.
    Key1,
    /// Digit 2.
    Key2,
    /// Digit 3.
    Key3,
    /// Digit 4.
    Key4,
    /// Digit 5.
    Key5,
    /// Digit 6.
    Key6,
    /// Digit 7.
    Key7,
    /// Digit 8.
    Key8,
    /// Digit 9.
    Key9,

    /// Function key F1.
    F1,
    /// Function key F2.
    F2,
    /// Function key F3.
    F3,
    /// Function key F4.
    F4,
    /// Function key F5.
    F5,
    /// Function key F6.
    F6,
    /// Function key F7.
    F7,
    /// Function key F8.
    F8,
    /// Function key F9.
    F9,
    /// Function key F10.
    F10,
    /// Function key F11.
    F11,
    /// Function key F12.
    F12,

    /// Up arrow.
    Up,
    /// Down arrow.
    Down,
    /// Left arrow.
    Left,
    /// Right arrow.
    Right,
    /// Home key.
    Home,
    /// End key.
    End,
    /// Page Up key.
    PageUp,
    /// Page Down key.
    PageDown,

    /// Backspace key.
    Backspace,
    /// Delete key.
    Delete,
    /// Insert key.
    Insert,
    /// Enter / Return key.
    Enter,
    /// Tab key.
    Tab,

    /// Shift modifier key.
    Shift,
    /// Control modifier key (Cmd on macOS).
    Control,
    /// Alt modifier key (Option on macOS).
    Alt,
    /// Super / Meta key (Windows key, Cmd on some configs).
    Super,

    /// Space bar.
    Space,
    /// Escape key.
    Escape,

    /// Unknown or unmapped key.
    Unknown,
}

/// Modifier key state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlatformModifiers {
    /// Shift key held.
    pub shift: bool,
    /// Control key held (Cmd on macOS).
    pub control: bool,
    /// Alt key held (Option on macOS).
    pub alt: bool,
    /// Super/Meta key held (Windows key, Cmd on some configs).
    pub super_key: bool,
}

impl PlatformModifiers {
    /// Create empty modifiers (no keys held).
    pub const fn empty() -> Self {
        Self {
            shift: false,
            control: false,
            alt: false,
            super_key: false,
        }
    }

    /// Check if any modifier is held.
    pub const fn any(&self) -> bool {
        self.shift || self.control || self.alt || self.super_key
    }
}

/// Trait for external platform backends.
///
/// Implement this trait to add support for a new platform to Lumina.
/// The trait provides the minimal interface needed for Lumina to:
/// - Create a GPU rendering surface
/// - Receive input events
/// - Manage window lifecycle
///
/// # Thread Safety
///
/// Implementations must be `Send` to allow the backend to be used across
/// threads in async contexts. If your platform requires single-threaded
/// access, use interior mutability with appropriate synchronization.
///
/// # Example
///
/// See the [module documentation](self) for a complete example.
pub trait PlatformBackend: Send {
    /// Get the current window/surface size in physical pixels.
    ///
    /// This is used to configure the swap chain and viewport.
    fn size(&self) -> (u32, u32);

    /// Get the scale factor (DPI scaling).
    ///
    /// Returns the ratio of physical pixels to logical pixels.
    /// For example, a 2x Retina display would return 2.0.
    ///
    /// Default implementation returns 1.0 (no scaling).
    fn scale_factor(&self) -> f64 {
        1.0
    }

    /// Poll for pending events without blocking.
    ///
    /// Returns all events that have occurred since the last call.
    /// This should be non-blocking - return an empty vec if no events.
    fn poll_events(&mut self) -> Vec<PlatformEvent>;

    /// Request a redraw of the window.
    ///
    /// This signals to the platform that the window contents need updating.
    /// The platform should eventually generate a `RedrawRequested` event.
    fn request_redraw(&mut self);

    /// Check if the window is still valid.
    ///
    /// Returns false if the window has been closed or destroyed.
    fn is_valid(&self) -> bool {
        true
    }

    /// Set the window title.
    ///
    /// Default implementation does nothing (for platforms without titles).
    fn set_title(&mut self, _title: &str) {}

    /// Set whether the cursor is visible.
    ///
    /// Default implementation does nothing.
    fn set_cursor_visible(&mut self, _visible: bool) {}

    /// Create a wgpu-compatible surface for rendering.
    ///
    /// This is called once during initialization. The returned surface
    /// must be compatible with the provided wgpu instance.
    ///
    /// # Safety
    ///
    /// The surface must remain valid for the lifetime of the backend.
    /// Implementations should ensure the underlying window/display
    /// connection outlives the surface.
    ///
    /// # Errors
    ///
    /// Returns `PlatformError::SurfaceCreation` if the surface cannot be created.
    fn create_surface<'a>(
        &'a self,
        instance: &wgpu::Instance,
    ) -> Result<wgpu::Surface<'a>, PlatformError>;
}

impl fmt::Debug for dyn PlatformBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (width, height) = self.size();
        f.debug_struct("PlatformBackend")
            .field("size", &(width, height))
            .field("scale_factor", &self.scale_factor())
            .field("is_valid", &self.is_valid())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Mock backend for testing
    struct MockBackend {
        width: u32,
        height: u32,
        events: Vec<PlatformEvent>,
        valid: bool,
    }

    impl MockBackend {
        fn new(width: u32, height: u32) -> Self {
            Self {
                width,
                height,
                events: Vec::new(),
                valid: true,
            }
        }

        fn push_event(&mut self, event: PlatformEvent) {
            self.events.push(event);
        }
    }

    impl PlatformBackend for MockBackend {
        fn size(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        fn poll_events(&mut self) -> Vec<PlatformEvent> {
            std::mem::take(&mut self.events)
        }

        fn request_redraw(&mut self) {
            self.events.push(PlatformEvent::RedrawRequested);
        }

        fn is_valid(&self) -> bool {
            self.valid
        }

        fn create_surface<'a>(
            &'a self,
            _instance: &wgpu::Instance,
        ) -> Result<wgpu::Surface<'a>, PlatformError> {
            // Mock cannot create real surface
            Err(PlatformError::SurfaceCreation("mock backend".into()))
        }
    }

    #[test]
    fn mock_backend_size() {
        let backend = MockBackend::new(1920, 1080);
        assert_eq!(backend.size(), (1920, 1080));
    }

    #[test]
    fn mock_backend_default_scale() {
        let backend = MockBackend::new(800, 600);
        assert_eq!(backend.scale_factor(), 1.0);
    }

    #[test]
    fn mock_backend_events() {
        let mut backend = MockBackend::new(800, 600);
        backend.push_event(PlatformEvent::Focused);
        backend.push_event(PlatformEvent::PointerMoved { x: 100.0, y: 200.0 });

        let events = backend.poll_events();
        assert_eq!(events.len(), 2);

        // Events are consumed
        let events = backend.poll_events();
        assert!(events.is_empty());
    }

    #[test]
    fn mock_backend_redraw() {
        let mut backend = MockBackend::new(800, 600);
        backend.request_redraw();

        let events = backend.poll_events();
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], PlatformEvent::RedrawRequested));
    }

    #[test]
    fn modifiers_empty() {
        let mods = PlatformModifiers::empty();
        assert!(!mods.any());
    }

    #[test]
    fn modifiers_any() {
        let mods = PlatformModifiers {
            shift: true,
            ..Default::default()
        };
        assert!(mods.any());
    }

    #[test]
    fn platform_error_display() {
        let err = PlatformError::SurfaceCreation("test".into());
        assert_eq!(err.to_string(), "failed to create surface: test");
    }
}
