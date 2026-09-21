//! Platform integration for direct rendering and desktop features.
//!
//! This module provides:
//!
//! - **Winit**: Integration helpers for winit-based applications (cursor, etc.)
//! - **DRM/KMS**: Direct rendering on Linux without a window manager
//! - **Desktop**: Native OS integration (file dialogs, system tray, menus, clipboard)
//!
//! # Winit Integration
//!
//! For winit-based applications, use the [`winit`] module to apply platform effects:
//!
//! ```rust,ignore
//! use lumina::platform::winit as lumina_winit;
//!
//! let output = renderer.frame(clear, time)?
//!     .animated_view_tree(&tree)
//!     .present()?;
//!
//! // Apply cursor changes automatically
//! lumina_winit::apply_cursor(&window, output.cursor);
//! ```
//!
//! # Feature Flags
//!
//! - `platform-drm`: Enables DRM/KMS and evdev input (Linux only, no C library dependencies)
//! - `platform-logind`: Session handling for the DRM route through logind over D-Bus
//! - `platform-gbm`: Adds GBM buffer support for zero-copy GPU rendering (requires libgbm)
//! - `desktop`: Enables desktop integration features (not available on WASM)
//!
//! # DRM/KMS Usage
//!
//! ```rust,ignore
//! use lumina::platform::{DrmDevice, DisplayConfig, InputProcessor};
//!
//! // Open the default DRM device
//! let device = DrmDevice::open_default()?;
//!
//! // Find connected displays
//! let connectors = device.connectors()?;
//! let display = connectors.iter().find(|c| c.connected).unwrap();
//!
//! // Configure the display with its preferred mode
//! let mode = display.modes.iter().find(|m| m.preferred).unwrap();
//! let mut presenter = DrmPresenter::new(&device, display.handle, mode.clone())?;
//!
//! // Set up input handling, positioned onto that mode
//! let mut input = InputProcessor::new(mode.width, mode.height)?;
//!
//! // Each frame: evdev into the tree, GPU render, copy to the display
//! for event in input.poll() {
//!     tree.handle_evdev_event(gpu.interaction_state_mut(), &event);
//! }
//! presenter.present_rgba(&gpu.render_view_tree(&tree, wgpu::Color::BLACK)?)?;
//! ```
//!
//! # Desktop Integration Usage
//!
//! ```rust,ignore
//! use lumina::{FileDialog, FileDialogConfig, FileFilter, Clipboard};
//!
//! // Open a file dialog
//! let config = FileDialogConfig::new()
//!     .title("Open Image")
//!     .filter(FileFilter::IMAGE);
//!
//! if let Some(path) = FileDialog::open_file(config) {
//!     println!("Selected: {:?}", path);
//! }
//!
//! // Access clipboard
//! let mut clipboard = Clipboard::new()?;
//! clipboard.set_text("Hello!")?;
//! ```
//!
//! # Permissions (Linux DRM/KMS)
//!
//! DRM access typically requires membership in the `video` group or
//! running as root:
//!
//! ```bash
//! sudo usermod -a -G video $USER
//! ```
//!
//! Input device access requires membership in the `input` group:
//!
//! ```bash
//! sudo usermod -a -G input $USER
//! ```

// Winit integration (always available since winit is a core dependency)
pub mod winit;

// DRM/KMS module (Linux only with platform-drm feature)
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub mod drm;

// evdev input module (Linux only with platform-drm feature)
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub mod input;

// logind session handling for the DRM route (Linux only with platform-logind)
#[cfg(all(target_os = "linux", feature = "platform-logind"))]
pub mod session;

// Desktop integration module (non-WASM; clipboard alone also lives here)
#[cfg(all(
    not(target_arch = "wasm32"),
    any(feature = "desktop", feature = "clipboard")
))]
pub mod desktop;

// Re-export DRM types for convenience
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub use drm::{
    ConnectorHandle, ConnectorInfo, CrtcHandle, DisplayConfig, DrmDevice, DrmError, DrmPresenter,
    DumbBuffer, ModeInfo,
};

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub use input::{InputError, InputEvent, InputProcessor, TouchGesture, TouchState};

#[cfg(all(target_os = "linux", feature = "platform-gbm"))]
pub use drm::GbmBuffer;

#[cfg(all(target_os = "linux", feature = "platform-logind"))]
pub use session::{
    DeviceClass, LogindSession, PauseKind, SessionAction, SessionError, SessionEvent, SessionPhase,
    SessionState, device_numbers,
};

// Re-export desktop types for convenience
#[cfg(all(not(target_arch = "wasm32"), feature = "clipboard"))]
pub use desktop::{Clipboard, ClipboardError, ClipboardImage};
#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
pub use desktop::{
    FileDialog, FileDialogConfig, FileFilter, MotionPreference, SystemPreferences, SystemTray,
    TrayConfig, TrayError, TrayMenuEntry, TrayMenuItem,
};

/// Whether the host follows Apple keyboard conventions: ⌘ as the primary
/// shortcut modifier, ⌥ for word-wise movement, ⌘+arrows for line/document
/// jumps, and symbol-style shortcut display.
///
/// Native builds resolve this at compile time. Web builds resolve it at
/// runtime from the browser's platform string — one wasm binary serves every
/// visitor, so the host platform cannot be a compile-time fact there. All
/// keyboard-convention branching must go through this function, never
/// `cfg!(target_os = "macos")`, or Mac users in browsers get Windows-style
/// bindings.
pub fn mac_keyboard_conventions() -> bool {
    if let Some(forced) = MAC_CONVENTIONS_OVERRIDE.with(|cell| cell.get()) {
        return forced;
    }
    #[cfg(target_arch = "wasm32")]
    {
        thread_local! {
            static DETECTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
        }
        DETECTED.with(|cache| {
            if let Some(known) = cache.get() {
                return known;
            }
            let mac_like = web_sys::window()
                .map(|window| {
                    let navigator = window.navigator();
                    // `platform` is the reliable signal ("MacIntel", "iPhone",
                    // …); the user agent covers engines that stub it out.
                    let platform = navigator.platform().unwrap_or_default();
                    let user_agent = navigator.user_agent().unwrap_or_default();
                    ["Mac", "iPhone", "iPad", "iPod"]
                        .iter()
                        .any(|p| platform.contains(p))
                        || user_agent.contains("Mac OS X")
                })
                .unwrap_or(false);
            cache.set(Some(mac_like));
            mac_like
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        cfg!(any(target_os = "macos", target_os = "ios"))
    }
}

thread_local! {
    static MAC_CONVENTIONS_OVERRIDE: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Overrides [`mac_keyboard_conventions`] for the current thread.
///
/// `Some(value)` forces the answer; `None` restores platform detection.
/// For tests that render convention-dependent content (shortcut labels)
/// deterministically across platforms, and for embedders that let users
/// choose a keymap style explicitly.
pub fn set_mac_keyboard_conventions(forced: Option<bool>) {
    MAC_CONVENTIONS_OVERRIDE.with(|cell| cell.set(forced));
}

// ColorScheme — always available on all platforms.
// On desktop with the `desktop` feature, re-exports from desktop::preferences.
// On WASM or without the `desktop` feature, provides a standalone definition.
#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
pub use desktop::ColorScheme;

#[cfg(any(target_arch = "wasm32", not(feature = "desktop")))]
mod color_scheme_fallback {
    /// System color scheme preference (light or dark).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub enum ColorScheme {
        /// Light color scheme (default).
        #[default]
        Light,
        /// Dark color scheme.
        Dark,
    }

    impl ColorScheme {
        /// Detect the current system color scheme.
        pub fn detect() -> Self {
            #[cfg(target_arch = "wasm32")]
            {
                if let Some(window) = web_sys::window() {
                    if let Ok(Some(mq)) = window.match_media("(prefers-color-scheme: dark)") {
                        if mq.matches() {
                            return Self::Dark;
                        }
                    }
                }
                Self::Light
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                Self::Light
            }
        }

        /// Returns `true` if this is the dark color scheme.
        pub fn is_dark(self) -> bool {
            matches!(self, Self::Dark)
        }

        /// Returns `true` if this is the light color scheme.
        pub fn is_light(self) -> bool {
            matches!(self, Self::Light)
        }

        /// Convert from winit's Theme enum.
        pub fn from_winit(theme: ::winit::window::Theme) -> Self {
            match theme {
                ::winit::window::Theme::Light => Self::Light,
                ::winit::window::Theme::Dark => Self::Dark,
            }
        }

        /// Convert to winit's Theme enum.
        pub fn to_winit(self) -> ::winit::window::Theme {
            match self {
                Self::Light => ::winit::window::Theme::Light,
                Self::Dark => ::winit::window::Theme::Dark,
            }
        }
    }

    impl std::fmt::Display for ColorScheme {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Light => write!(f, "light"),
                Self::Dark => write!(f, "dark"),
            }
        }
    }
}

#[cfg(any(target_arch = "wasm32", not(feature = "desktop")))]
pub use color_scheme_fallback::ColorScheme;
