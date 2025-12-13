//! Mock DRM types for testing without hardware.
//!
//! This module provides mock implementations of DRM types that can be
//! used in unit tests and CI environments where no GPU is available.

use super::device::{ConnectorHandle, ConnectorInfo, ConnectorType, CrtcHandle, DrmError, ModeInfo};
use super::modesetting::FramebufferHandle;

/// A mock DRM device for testing.
///
/// # Example
///
/// ```rust
/// use lumina::platform::drm::mock::{MockDrmDevice, MockConnector};
///
/// let device = MockDrmDevice::new();
/// let connectors = device.connectors().unwrap();
/// assert_eq!(connectors.len(), 1);
/// assert!(connectors[0].connected);
/// ```
#[derive(Debug, Clone)]
pub struct MockDrmDevice {
    connectors: Vec<MockConnector>,
    crtcs: Vec<CrtcHandle>,
    supports_dumb: bool,
    supports_prime: bool,
    fail_next: bool,
}

impl Default for MockDrmDevice {
    fn default() -> Self {
        Self::new()
    }
}

impl MockDrmDevice {
    /// Create a new mock device with a single connected 1080p display.
    pub fn new() -> Self {
        Self {
            connectors: vec![MockConnector::connected_1080p()],
            crtcs: vec![CrtcHandle(1)],
            supports_dumb: true,
            supports_prime: true,
            fail_next: false,
        }
    }

    /// Create a mock device with no displays connected.
    pub fn with_no_displays() -> Self {
        Self {
            connectors: vec![MockConnector::disconnected()],
            crtcs: vec![CrtcHandle(1)],
            supports_dumb: true,
            supports_prime: true,
            fail_next: false,
        }
    }

    /// Create a mock device with multiple displays.
    pub fn with_displays(displays: Vec<MockConnector>) -> Self {
        let crtcs = (0..displays.len() as u32)
            .map(|i| CrtcHandle(i + 1))
            .collect();

        Self {
            connectors: displays,
            crtcs,
            supports_dumb: true,
            supports_prime: true,
            fail_next: false,
        }
    }

    /// Create a mock device that doesn't support dumb buffers.
    pub fn without_dumb_buffers() -> Self {
        Self {
            supports_dumb: false,
            ..Self::new()
        }
    }

    /// Configure the next operation to fail.
    pub fn fail_next(&mut self) {
        self.fail_next = true;
    }

    /// Get all connectors on this device.
    pub fn connectors(&self) -> Result<Vec<ConnectorInfo>, DrmError> {
        if self.fail_next {
            return Err(DrmError::ResourceQuery("mock failure".to_string()));
        }

        Ok(self.connectors.iter().map(|c| c.to_info()).collect())
    }

    /// Check if dumb buffers are supported.
    pub fn supports_dumb_buffers(&self) -> bool {
        self.supports_dumb
    }

    /// Check if PRIME is supported.
    pub fn supports_prime(&self) -> bool {
        self.supports_prime
    }

    /// Get available CRTCs.
    pub fn crtcs(&self) -> &[CrtcHandle] {
        &self.crtcs
    }

    /// Add a connector to the device.
    pub fn add_connector(&mut self, connector: MockConnector) {
        self.connectors.push(connector);
    }

    /// Remove all CRTCs (for testing CRTC allocation failures).
    pub fn remove_all_crtcs(&mut self) {
        self.crtcs.clear();
    }
}

/// A mock display connector.
#[derive(Debug, Clone)]
pub struct MockConnector {
    /// Connector handle.
    pub handle: ConnectorHandle,
    /// Connector name.
    pub name: String,
    /// Whether a display is connected.
    pub connected: bool,
    /// Available display modes.
    pub modes: Vec<MockMode>,
    /// Physical size in mm.
    pub physical_size_mm: (u32, u32),
    /// Connector type.
    pub connector_type: ConnectorType,
}

impl MockConnector {
    /// Create a connected 1080p @ 60Hz display.
    pub fn connected_1080p() -> Self {
        Self {
            handle: ConnectorHandle(1),
            name: "HDMI-A-1".to_string(),
            connected: true,
            modes: vec![
                MockMode::new(1920, 1080, 60, true),
                MockMode::new(1920, 1080, 50, false),
                MockMode::new(1280, 720, 60, false),
            ],
            physical_size_mm: (527, 296), // ~24" display
            connector_type: ConnectorType::Hdmi,
        }
    }

    /// Create a connected 4K @ 60Hz display.
    pub fn connected_4k() -> Self {
        Self {
            handle: ConnectorHandle(2),
            name: "DP-1".to_string(),
            connected: true,
            modes: vec![
                MockMode::new(3840, 2160, 60, true),
                MockMode::new(3840, 2160, 30, false),
                MockMode::new(1920, 1080, 60, false),
            ],
            physical_size_mm: (600, 340), // ~27" display
            connector_type: ConnectorType::DisplayPort,
        }
    }

    /// Create a connected high-refresh gaming display.
    pub fn connected_144hz() -> Self {
        Self {
            handle: ConnectorHandle(3),
            name: "DP-2".to_string(),
            connected: true,
            modes: vec![
                MockMode::new(2560, 1440, 144, true),
                MockMode::new(2560, 1440, 120, false),
                MockMode::new(2560, 1440, 60, false),
            ],
            physical_size_mm: (597, 336), // ~27" display
            connector_type: ConnectorType::DisplayPort,
        }
    }

    /// Create a disconnected connector.
    pub fn disconnected() -> Self {
        Self {
            handle: ConnectorHandle(99),
            name: "HDMI-A-2".to_string(),
            connected: false,
            modes: vec![],
            physical_size_mm: (0, 0),
            connector_type: ConnectorType::Hdmi,
        }
    }

    /// Create a laptop internal display.
    pub fn laptop_display() -> Self {
        Self {
            handle: ConnectorHandle(4),
            name: "eDP-1".to_string(),
            connected: true,
            modes: vec![
                MockMode::new(1920, 1200, 60, true),
            ],
            physical_size_mm: (344, 215), // ~15.6" laptop
            connector_type: ConnectorType::Edp,
        }
    }

    /// Convert to ConnectorInfo.
    pub fn to_info(&self) -> ConnectorInfo {
        ConnectorInfo {
            handle: self.handle,
            name: self.name.clone(),
            connected: self.connected,
            modes: self.modes.iter().map(|m| m.to_mode_info()).collect(),
            physical_size_mm: self.physical_size_mm,
            connector_type: self.connector_type,
        }
    }
}

/// A mock display mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockMode {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Refresh rate in Hz.
    pub refresh_hz: u32,
    /// Whether this is the preferred mode.
    pub preferred: bool,
}

impl MockMode {
    /// Create a new mock mode.
    pub fn new(width: u32, height: u32, refresh_hz: u32, preferred: bool) -> Self {
        Self {
            width,
            height,
            refresh_hz,
            preferred,
        }
    }

    /// Convert to ModeInfo (without the raw DRM mode).
    #[cfg(not(feature = "platform-drm"))]
    pub fn to_mode_info(&self) -> ModeInfo {
        ModeInfo::new(self.width, self.height, self.refresh_hz, self.preferred)
    }

    /// For platform-drm builds, we can't create a real ModeInfo without the raw mode.
    #[cfg(feature = "platform-drm")]
    pub fn to_mode_info(&self) -> ModeInfo {
        // This won't work for actual mode setting, only for testing connector info
        ModeInfo {
            width: self.width,
            height: self.height,
            refresh_hz: self.refresh_hz,
            preferred: self.preferred,
            name: format!("{}x{}", self.width, self.height),
            raw: drm::control::Mode::default(),
        }
    }
}

/// A mock dumb buffer for testing.
#[derive(Debug)]
pub struct MockDumbBuffer {
    width: u32,
    height: u32,
    data: Vec<u8>,
    fb_handle: FramebufferHandle,
}

impl MockDumbBuffer {
    /// Create a new mock buffer.
    pub fn new(width: u32, height: u32) -> Self {
        static NEXT_FB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);

        let fb_id = NEXT_FB.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

        Self {
            width,
            height,
            data: vec![0u8; (width * height * 4) as usize],
            fb_handle: FramebufferHandle(fb_id),
        }
    }

    /// Get the framebuffer handle.
    pub fn framebuffer(&self) -> FramebufferHandle {
        self.fb_handle
    }

    /// Get mutable access to pixel data.
    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// Clear to a solid color.
    pub fn clear(&mut self, color: u32) {
        let bytes = color.to_le_bytes();
        for chunk in self.data.chunks_exact_mut(4) {
            chunk.copy_from_slice(&bytes);
        }
    }

    /// Get buffer dimensions.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_device_default_has_one_display() {
        let device = MockDrmDevice::new();
        let connectors = device.connectors().unwrap();
        assert_eq!(connectors.len(), 1);
        assert!(connectors[0].connected);
    }

    #[test]
    fn mock_device_no_displays() {
        let device = MockDrmDevice::with_no_displays();
        let connectors = device.connectors().unwrap();
        assert!(!connectors[0].connected);
    }

    #[test]
    fn mock_device_multiple_displays() {
        let device = MockDrmDevice::with_displays(vec![
            MockConnector::connected_1080p(),
            MockConnector::connected_4k(),
            MockConnector::disconnected(),
        ]);
        let connectors = device.connectors().unwrap();
        assert_eq!(connectors.len(), 3);
        assert!(connectors[0].connected);
        assert!(connectors[1].connected);
        assert!(!connectors[2].connected);
    }

    #[test]
    fn mock_device_fail_next() {
        let mut device = MockDrmDevice::new();
        device.fail_next();

        let result = device.connectors();
        assert!(result.is_err());
    }

    #[test]
    fn mock_connector_1080p_has_modes() {
        let connector = MockConnector::connected_1080p();
        assert_eq!(connector.modes.len(), 3);
        assert!(connector.modes[0].preferred);
        assert_eq!(connector.modes[0].width, 1920);
        assert_eq!(connector.modes[0].height, 1080);
    }

    #[test]
    fn mock_connector_4k_has_modes() {
        let connector = MockConnector::connected_4k();
        let preferred = connector.modes.iter().find(|m| m.preferred).unwrap();
        assert_eq!(preferred.width, 3840);
        assert_eq!(preferred.height, 2160);
    }

    #[test]
    fn mock_buffer_creation() {
        let mut buffer = MockDumbBuffer::new(100, 100);
        assert_eq!(buffer.dimensions(), (100, 100));
        assert_eq!(buffer.data_mut().len(), 100 * 100 * 4);
    }

    #[test]
    fn mock_buffer_clear() {
        let mut buffer = MockDumbBuffer::new(10, 10);
        buffer.clear(0xFFFF0000); // Red

        let data = buffer.data_mut();
        // Check first pixel (BGRA format, little endian)
        assert_eq!(data[0..4], [0x00, 0x00, 0xFF, 0xFF]);
    }

    #[test]
    fn mock_buffer_unique_handles() {
        let buffer1 = MockDumbBuffer::new(100, 100);
        let buffer2 = MockDumbBuffer::new(100, 100);
        assert_ne!(buffer1.framebuffer(), buffer2.framebuffer());
    }

    #[test]
    fn mock_mode_equality() {
        let m1 = MockMode::new(1920, 1080, 60, true);
        let m2 = MockMode::new(1920, 1080, 60, true);
        let m3 = MockMode::new(1920, 1080, 144, true);

        assert_eq!(m1, m2);
        assert_ne!(m1, m3);
    }

    #[test]
    fn mock_connector_to_info() {
        let connector = MockConnector::connected_1080p();
        let info = connector.to_info();

        assert_eq!(info.name, "HDMI-A-1");
        assert!(info.connected);
        assert_eq!(info.modes.len(), 3);
    }

    #[test]
    fn mock_device_without_dumb_buffers() {
        let device = MockDrmDevice::without_dumb_buffers();
        assert!(!device.supports_dumb_buffers());
    }

    #[test]
    fn mock_device_add_connector() {
        let mut device = MockDrmDevice::new();
        device.add_connector(MockConnector::connected_4k());

        let connectors = device.connectors().unwrap();
        assert_eq!(connectors.len(), 2);
    }

    #[test]
    fn mock_device_no_crtcs() {
        let mut device = MockDrmDevice::new();
        device.remove_all_crtcs();
        assert!(device.crtcs().is_empty());
    }
}
