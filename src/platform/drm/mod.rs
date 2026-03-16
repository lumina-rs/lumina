//! DRM/KMS (Direct Rendering Manager / Kernel Mode Setting) integration.
//!
//! This module provides direct access to display hardware on Linux systems,
//! bypassing the need for a window manager or display server.
//!
//! # Privileges
//!
//! Accessing DRM devices (`/dev/dri/card*`) requires the calling process to have
//! permission to open those device nodes. Typically this means membership in the
//! `video` group, or `CAP_SYS_ADMIN` capability. On systemd-based systems with
//! `logind`, the session manager grants access automatically for the active seat.
//!
//! # Architecture
//!
//! ```text
//! ┌─────────────┐     ┌─────────────┐     ┌─────────────┐
//! │  DrmDevice  │────>│DisplayConfig│────>│ DumbBuffer  │
//! │  (card0)    │     │ (CRTC+mode) │     │  or GBM     │
//! └─────────────┘     └─────────────┘     └─────────────┘
//!        │                   │                   │
//!        └───── connectors ──┴──── page flip ────┘
//! ```
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::platform::drm::{DrmDevice, DisplayConfig, DumbBuffer};
//!
//! // Open GPU
//! let device = DrmDevice::open_default()?;
//!
//! // Find display and mode
//! let connectors = device.connectors()?;
//! let conn = connectors.iter().find(|c| c.connected).unwrap();
//! let mode = conn.modes.iter().find(|m| m.preferred).unwrap();
//!
//! // Configure output
//! let mut config = DisplayConfig::new(&device, conn.handle, mode.clone())?;
//!
//! // Create framebuffer
//! let mut buffer = DumbBuffer::new(&device, mode.width, mode.height)?;
//! buffer.clear(0xFF1a1a2e); // Dark blue
//!
//! // Display it
//! config.set_framebuffer(buffer.framebuffer())?;
//! ```

mod device;
mod modesetting;
mod buffer;

pub use device::{DrmDevice, DrmError, ConnectorInfo, ConnectorHandle, CrtcHandle, ModeInfo};
pub use modesetting::DisplayConfig;
pub use buffer::DumbBuffer;

#[cfg(feature = "platform-gbm")]
pub use buffer::GbmBuffer;

#[cfg(test)]
pub mod mock;

#[cfg(test)]
pub use mock::{MockDrmDevice, MockConnector, MockMode};
