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
//! let config = DisplayConfig::new(device, display.handle, mode.clone())?;
//!
//! // Set up input handling
//! let input = InputProcessor::new()?;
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

// Winit integration (non-WASM, always available since winit is a core dependency)
#[cfg(not(target_arch = "wasm32"))]
pub mod winit;

// DRM/KMS module (Linux only with platform-drm feature)
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub mod drm;

// evdev input module (Linux only with platform-drm feature)
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub mod input;

// Desktop integration module (non-WASM with desktop feature)
#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
pub mod desktop;

// Re-export DRM types for convenience
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub use drm::{
    ConnectorHandle, ConnectorInfo, CrtcHandle, DisplayConfig, DrmDevice, DrmError, DumbBuffer,
    ModeInfo,
};

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub use input::{InputError, InputEvent, InputProcessor, TouchGesture, TouchState};

#[cfg(all(target_os = "linux", feature = "platform-gbm"))]
pub use drm::GbmBuffer;

// Re-export desktop types for convenience
#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
pub use desktop::{
    AppMenuBar, Clipboard, ClipboardError, ClipboardImage, ColorScheme, FileDialog,
    FileDialogConfig, FileFilter, MenuEntry, MenuError, MenuItemDef, MotionPreference,
    SubmenuDef, SystemPreferences, SystemTray, TrayConfig, TrayError, TrayMenuEntry, TrayMenuItem,
};
