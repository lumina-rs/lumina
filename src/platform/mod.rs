//! Platform integration for direct rendering without a window manager.
//!
//! This module provides support for DRM/KMS direct rendering on Linux,
//! enabling Lumina to run in kiosk mode, as an embedded UI, or as
//! part of an OS compositor.
//!
//! # Feature Flags
//!
//! - `platform-drm`: Enables DRM/KMS and evdev input (no C library dependencies)
//! - `platform-gbm`: Adds GBM buffer support for zero-copy GPU rendering
//!   (requires libgbm system library)
//!
//! # Usage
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
//! # Permissions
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

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub mod drm;

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub mod input;

// Re-export main types for convenience
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub use drm::{
    ConnectorHandle, ConnectorInfo, CrtcHandle, DrmDevice, DrmError, DumbBuffer, ModeInfo,
    DisplayConfig,
};

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub use input::{InputEvent, InputProcessor, InputError, TouchGesture, TouchState};

#[cfg(all(target_os = "linux", feature = "platform-gbm"))]
pub use drm::GbmBuffer;
