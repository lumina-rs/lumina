//! DRM device enumeration and management.
//!
//! This module provides safe abstractions for opening DRM devices
//! and querying their capabilities.

use std::os::unix::io::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;
use thiserror::Error;

#[cfg(feature = "platform-drm")]
use drm::Device;
#[cfg(feature = "platform-drm")]
use drm::control::{Device as ControlDevice, ResourceHandles};

/// A handle to a DRM connector (display output).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnectorHandle(pub(crate) u32);

/// A handle to a CRTC (CRT Controller - display pipeline).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CrtcHandle(pub(crate) u32);

/// Information about a display connector.
#[derive(Debug, Clone)]
pub struct ConnectorInfo {
    /// The connector handle for use with DisplayConfig.
    pub handle: ConnectorHandle,
    /// Human-readable name (e.g., "HDMI-A-1", "DP-1").
    pub name: String,
    /// Whether a display is currently connected.
    pub connected: bool,
    /// Available display modes for this connector.
    pub modes: Vec<ModeInfo>,
    /// Physical display size in millimeters (0, 0) if unknown.
    pub physical_size_mm: (u32, u32),
    /// Connector type (HDMI, DP, eDP, etc.).
    pub connector_type: ConnectorType,
}

/// Type of display connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectorType {
    /// Unknown connector type.
    Unknown,
    /// VGA (legacy analog).
    Vga,
    /// DVI (digital/analog).
    Dvi,
    /// HDMI.
    Hdmi,
    /// DisplayPort.
    DisplayPort,
    /// Embedded DisplayPort (laptop panels).
    Edp,
    /// LVDS (laptop panels, legacy).
    Lvds,
    /// DSI (mobile displays).
    Dsi,
    /// Composite video (legacy).
    Composite,
    /// Virtual connector (for testing).
    Virtual,
}

/// Display mode information.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeInfo {
    /// Horizontal resolution in pixels.
    pub width: u32,
    /// Vertical resolution in pixels.
    pub height: u32,
    /// Refresh rate in Hz.
    pub refresh_hz: u32,
    /// Whether this is the preferred/native mode.
    pub preferred: bool,
    /// Mode name from the driver (e.g., "1920x1080").
    pub name: String,
    /// Internal mode data for use with DRM APIs.
    #[cfg(feature = "platform-drm")]
    pub(crate) raw: drm::control::Mode,
}

#[cfg(not(feature = "platform-drm"))]
impl ModeInfo {
    /// Create a new ModeInfo (for testing without platform-drm feature).
    pub fn new(width: u32, height: u32, refresh_hz: u32, preferred: bool) -> Self {
        Self {
            width,
            height,
            refresh_hz,
            preferred,
            name: format!("{}x{}", width, height),
        }
    }
}

/// Errors that can occur when working with DRM devices.
#[derive(Debug, Error)]
pub enum DrmError {
    /// No DRM device was found on the system.
    #[error("no DRM device found - ensure /dev/dri/card* exists")]
    NoDeviceFound,

    /// Failed to open the DRM device.
    #[error("failed to open DRM device '{path}': {source}")]
    Open {
        /// The path that failed to open.
        path: String,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Permission denied when accessing DRM device.
    #[error(
        "permission denied accessing '{path}' - add user to 'video' group: sudo usermod -a -G video $USER"
    )]
    PermissionDenied {
        /// The path that was denied.
        path: String,
    },

    /// Failed to query DRM resources.
    #[error("failed to query DRM resources: {0}")]
    ResourceQuery(String),

    /// Failed to set display mode.
    #[error("mode setting failed: {0}")]
    ModeSetting(String),

    /// Failed to create or manage a buffer.
    #[error("buffer operation failed: {0}")]
    Buffer(String),

    /// The requested display mode is not available.
    #[error("mode {width}x{height}@{refresh}Hz not available on this connector")]
    ModeNotFound {
        /// Requested width.
        width: u32,
        /// Requested height.
        height: u32,
        /// Requested refresh rate.
        refresh: u32,
    },

    /// No suitable CRTC available for the connector.
    #[error("no CRTC available for connector - all CRTCs may be in use")]
    NoCrtcAvailable,

    /// The connector has no display connected.
    #[error("no display connected to this connector")]
    NoDisplayConnected,

    /// The device doesn't support the required capability.
    #[error("device doesn't support required capability: {0}")]
    UnsupportedCapability(String),
}

/// A DRM (Direct Rendering Manager) device handle.
///
/// This provides access to GPU hardware for direct rendering,
/// bypassing the window manager.
///
/// # Example
///
/// ```rust,ignore
/// use lumina::platform::DrmDevice;
///
/// // Open the default GPU
/// let device = DrmDevice::open_default()?;
///
/// // List connected displays
/// for connector in device.connectors()? {
///     println!("{}: connected={}", connector.name, connector.connected);
/// }
/// ```
pub struct DrmDevice {
    #[cfg(feature = "platform-drm")]
    fd: OwnedFd,
    #[cfg(not(feature = "platform-drm"))]
    _marker: std::marker::PhantomData<()>,
    /// Path used to open this device.
    path: String,
    /// Whether the device supports dumb buffers.
    has_dumb_buffers: bool,
    /// Whether the device supports PRIME (buffer sharing).
    has_prime: bool,
}

#[cfg(feature = "platform-drm")]
impl DrmDevice {
    /// Open a DRM device by path (e.g., "/dev/dri/card0").
    ///
    /// # Errors
    ///
    /// Returns `DrmError::Open` if the device cannot be opened,
    /// or `DrmError::PermissionDenied` if access is denied.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, DrmError> {
        use std::fs::OpenOptions;
        use std::os::unix::fs::OpenOptionsExt;

        let path_str = path.as_ref().to_string_lossy().to_string();

        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_CLOEXEC)
            .open(path.as_ref())
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    DrmError::PermissionDenied {
                        path: path_str.clone(),
                    }
                } else {
                    DrmError::Open {
                        path: path_str.clone(),
                        source: e,
                    }
                }
            })?;

        let fd = OwnedFd::from(file);

        // Create a temporary wrapper to check capabilities
        let temp_device = TempDrmDevice { fd: &fd };

        let has_dumb_buffers = temp_device.has_dumb_buffer_support();
        let has_prime = temp_device.has_prime_support();

        Ok(Self {
            fd,
            path: path_str,
            has_dumb_buffers,
            has_prime,
        })
    }

    /// Find and open the first available DRM device.
    ///
    /// Searches `/dev/dri/card0` through `/dev/dri/card7`.
    ///
    /// # Errors
    ///
    /// Returns `DrmError::NoDeviceFound` if no device can be opened.
    pub fn open_default() -> Result<Self, DrmError> {
        let mut last_error = None;

        for i in 0..8 {
            let path = format!("/dev/dri/card{}", i);
            match Self::open(&path) {
                Ok(device) => return Ok(device),
                Err(e) => last_error = Some(e),
            }
        }

        // Also try render nodes
        for i in 128..136 {
            let path = format!("/dev/dri/renderD{}", i);
            if let Ok(device) = Self::open(&path) {
                return Ok(device);
            }
        }

        match last_error {
            Some(DrmError::PermissionDenied { path }) => Err(DrmError::PermissionDenied { path }),
            _ => Err(DrmError::NoDeviceFound),
        }
    }

    /// Get information about all connectors (display outputs).
    ///
    /// # Errors
    ///
    /// Returns `DrmError::ResourceQuery` if the query fails.
    pub fn connectors(&self) -> Result<Vec<ConnectorInfo>, DrmError> {
        let resources = ControlDevice::resource_handles(self)
            .map_err(|e| DrmError::ResourceQuery(e.to_string()))?;

        let mut connectors = Vec::new();

        for handle in resources.connectors() {
            let info = self
                .get_connector(*handle, false)
                .map_err(|e| DrmError::ResourceQuery(e.to_string()))?;

            connectors.push(ConnectorInfo::from_drm(*handle, &info));
        }

        Ok(connectors)
    }

    /// Get all available CRTCs (display pipelines).
    pub fn crtcs(&self) -> Result<Vec<CrtcHandle>, DrmError> {
        let resources = ControlDevice::resource_handles(self)
            .map_err(|e| DrmError::ResourceQuery(e.to_string()))?;

        Ok(resources.crtcs().iter().map(|h| CrtcHandle(h.0)).collect())
    }

    /// Get the raw resource handles for advanced usage.
    pub(crate) fn resource_handles(&self) -> Result<ResourceHandles, DrmError> {
        ControlDevice::resource_handles(self).map_err(|e| DrmError::ResourceQuery(e.to_string()))
    }

    /// Check if dumb buffer creation is supported.
    pub fn supports_dumb_buffers(&self) -> bool {
        self.has_dumb_buffers
    }

    /// Check if PRIME buffer sharing is supported.
    pub fn supports_prime(&self) -> bool {
        self.has_prime
    }

    /// Get the path used to open this device.
    pub fn path(&self) -> &str {
        &self.path
    }
}

#[cfg(feature = "platform-drm")]
impl AsFd for DrmDevice {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

#[cfg(feature = "platform-drm")]
impl Device for DrmDevice {}

#[cfg(feature = "platform-drm")]
impl ControlDevice for DrmDevice {}

// Temporary wrapper for capability checks before we have a full DrmDevice
#[cfg(feature = "platform-drm")]
struct TempDrmDevice<'a> {
    fd: &'a OwnedFd,
}

#[cfg(feature = "platform-drm")]
impl<'a> AsFd for TempDrmDevice<'a> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

#[cfg(feature = "platform-drm")]
impl<'a> Device for TempDrmDevice<'a> {}

#[cfg(feature = "platform-drm")]
impl<'a> TempDrmDevice<'a> {
    fn has_dumb_buffer_support(&self) -> bool {
        self.get_driver_capability(drm::DriverCapability::DumbBuffer)
            .map(|v| v != 0)
            .unwrap_or(false)
    }

    fn has_prime_support(&self) -> bool {
        self.get_driver_capability(drm::DriverCapability::Prime)
            .map(|v| v != 0)
            .unwrap_or(false)
    }
}

#[cfg(feature = "platform-drm")]
impl ConnectorInfo {
    fn from_drm(
        handle: drm::control::connector::Handle,
        info: &drm::control::connector::Info,
    ) -> Self {
        use drm::control::connector::State;

        let connected = matches!(info.state(), State::Connected);

        let modes: Vec<ModeInfo> = info
            .modes()
            .iter()
            .map(|m| {
                let (w, h) = m.size();
                ModeInfo {
                    width: w as u32,
                    height: h as u32,
                    refresh_hz: m.vrefresh(),
                    preferred: m
                        .mode_type()
                        .contains(drm::control::ModeTypeFlags::PREFERRED),
                    name: m.name().to_string_lossy().to_string(),
                    raw: m.clone(),
                }
            })
            .collect();

        let (phys_w, phys_h) = info.size();

        Self {
            handle: ConnectorHandle(handle.0),
            name: format!("{:?}-{}", info.interface(), info.interface_id()),
            connected,
            modes,
            physical_size_mm: (phys_w, phys_h),
            connector_type: ConnectorType::from_drm(info.interface()),
        }
    }
}

#[cfg(feature = "platform-drm")]
impl ConnectorType {
    fn from_drm(interface: drm::control::connector::Interface) -> Self {
        use drm::control::connector::Interface;
        match interface {
            Interface::VGA => ConnectorType::Vga,
            Interface::DVII | Interface::DVID | Interface::DVIA => ConnectorType::Dvi,
            Interface::HDMIA | Interface::HDMIB => ConnectorType::Hdmi,
            Interface::DisplayPort => ConnectorType::DisplayPort,
            Interface::EDP => ConnectorType::Edp,
            Interface::LVDS => ConnectorType::Lvds,
            Interface::DSI => ConnectorType::Dsi,
            Interface::Composite | Interface::SVideo => ConnectorType::Composite,
            Interface::Virtual => ConnectorType::Virtual,
            _ => ConnectorType::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drm_error_display_includes_path() {
        let err = DrmError::Open {
            path: "/dev/dri/card0".to_string(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "not found"),
        };
        let msg = err.to_string();
        assert!(msg.contains("/dev/dri/card0"));
        assert!(msg.contains("not found"));
    }

    #[test]
    fn drm_error_permission_includes_help() {
        let err = DrmError::PermissionDenied {
            path: "/dev/dri/card0".to_string(),
        };
        let msg = err.to_string();
        assert!(msg.contains("video"));
        assert!(msg.contains("usermod"));
    }

    #[test]
    fn drm_error_mode_not_found_includes_details() {
        let err = DrmError::ModeNotFound {
            width: 1920,
            height: 1080,
            refresh: 60,
        };
        let msg = err.to_string();
        assert!(msg.contains("1920"));
        assert!(msg.contains("1080"));
        assert!(msg.contains("60"));
    }

    #[test]
    fn drm_error_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<DrmError>();
    }

    #[test]
    fn connector_handle_equality() {
        let h1 = ConnectorHandle(42);
        let h2 = ConnectorHandle(42);
        let h3 = ConnectorHandle(43);
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
    }

    #[test]
    fn connector_type_debug() {
        assert_eq!(format!("{:?}", ConnectorType::Hdmi), "Hdmi");
        assert_eq!(format!("{:?}", ConnectorType::DisplayPort), "DisplayPort");
    }

    #[test]
    fn mode_info_equality() {
        #[cfg(not(feature = "platform-drm"))]
        {
            let m1 = ModeInfo::new(1920, 1080, 60, true);
            let m2 = ModeInfo::new(1920, 1080, 60, true);
            let m3 = ModeInfo::new(1920, 1080, 144, true);
            assert_eq!(m1, m2);
            assert_ne!(m1, m3);
        }
    }

    #[test]
    #[ignore = "requires DRM hardware - run with --ignored"]
    fn real_device_enumeration() {
        #[cfg(feature = "platform-drm")]
        {
            let device = DrmDevice::open_default();
            if let Ok(dev) = device {
                println!("Opened device: {}", dev.path());
                println!("Dumb buffers: {}", dev.supports_dumb_buffers());
                println!("PRIME: {}", dev.supports_prime());

                if let Ok(connectors) = dev.connectors() {
                    println!("Found {} connectors:", connectors.len());
                    for conn in &connectors {
                        println!(
                            "  {}: {:?}, connected={}",
                            conn.name, conn.connector_type, conn.connected
                        );
                        for mode in &conn.modes {
                            println!(
                                "    {}x{}@{}Hz{}",
                                mode.width,
                                mode.height,
                                mode.refresh_hz,
                                if mode.preferred { " (preferred)" } else { "" }
                            );
                        }
                    }
                }
            }
        }
    }
}
