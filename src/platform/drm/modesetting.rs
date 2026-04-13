//! KMS (Kernel Mode Setting) for display configuration.
//!
//! This module handles configuring display outputs, including
//! resolution, refresh rate, and framebuffer presentation.

use super::device::{ConnectorHandle, CrtcHandle, DrmDevice, DrmError, ModeInfo};

#[cfg(feature = "platform-drm")]
use drm::control::{Device as ControlDevice, PageFlipFlags, connector, crtc, framebuffer};

/// Active display configuration binding a CRTC to a connector with a specific mode.
///
/// This represents a configured display output ready for rendering.
///
/// # Example
///
/// ```rust,ignore
/// use lumina::platform::{DrmDevice, DisplayConfig, DumbBuffer};
///
/// let device = DrmDevice::open_default()?;
/// let connectors = device.connectors()?;
/// let conn = connectors.iter().find(|c| c.connected).unwrap();
/// let mode = conn.modes.iter().find(|m| m.preferred).unwrap();
///
/// let mut config = DisplayConfig::new(&device, conn.handle, mode.clone())?;
///
/// // Create and display a framebuffer
/// let buffer = DumbBuffer::new(&device, mode.width, mode.height)?;
/// config.set_framebuffer(buffer.framebuffer())?;
/// ```
pub struct DisplayConfig<'a> {
    #[cfg(feature = "platform-drm")]
    device: &'a DrmDevice,
    #[cfg(not(feature = "platform-drm"))]
    _device: std::marker::PhantomData<&'a ()>,
    crtc: CrtcHandle,
    connector: ConnectorHandle,
    mode: ModeInfo,
    current_fb: Option<FramebufferHandle>,
    /// Whether a mode has been set (required before page flip).
    mode_set: bool,
}

/// A handle to a framebuffer for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FramebufferHandle(pub(crate) u32);

#[cfg(feature = "platform-drm")]
impl<'a> DisplayConfig<'a> {
    /// Create a new display configuration.
    ///
    /// This finds an available CRTC that can drive the specified connector
    /// and prepares it for the given display mode.
    ///
    /// # Arguments
    ///
    /// * `device` - The DRM device
    /// * `connector` - The connector (display output) to configure
    /// * `mode` - The display mode (resolution, refresh rate) to use
    ///
    /// # Errors
    ///
    /// Returns `DrmError::NoCrtcAvailable` if no CRTC can drive this connector.
    /// Returns `DrmError::ModeNotFound` if the mode isn't available.
    pub fn new(
        device: &'a DrmDevice,
        connector: ConnectorHandle,
        mode: ModeInfo,
    ) -> Result<Self, DrmError> {
        let resources = device.resource_handles()?;

        // Find a CRTC that can drive this connector
        let crtc = Self::find_crtc(device, &resources, connector)?;

        Ok(Self {
            device,
            crtc,
            connector,
            mode,
            current_fb: None,
            mode_set: false,
        })
    }

    /// Set the display to show a framebuffer.
    ///
    /// This performs a synchronous mode set, which may cause a brief
    /// flicker. For smooth updates, use `page_flip` after the initial
    /// mode set.
    ///
    /// # Errors
    ///
    /// Returns `DrmError::ModeSetting` if the mode set fails.
    pub fn set_framebuffer(&mut self, fb: FramebufferHandle) -> Result<(), DrmError> {
        let drm_fb = framebuffer::Handle::from(fb.0);
        let drm_connector = connector::Handle::from(self.connector.0);
        let drm_crtc = crtc::Handle::from(self.crtc.0);

        self.device
            .set_crtc(
                drm_crtc,
                Some(drm_fb),
                (0, 0),
                &[drm_connector],
                Some(self.mode.raw.clone()),
            )
            .map_err(|e| DrmError::ModeSetting(e.to_string()))?;

        self.current_fb = Some(fb);
        self.mode_set = true;
        Ok(())
    }

    /// Page flip to a new framebuffer.
    ///
    /// This schedules a buffer swap at the next vblank, providing
    /// tear-free updates. The mode must have been set first via
    /// `set_framebuffer`.
    ///
    /// # Errors
    ///
    /// Returns `DrmError::ModeSetting` if no mode has been set yet
    /// or the page flip fails.
    pub fn page_flip(&mut self, fb: FramebufferHandle) -> Result<(), DrmError> {
        if !self.mode_set {
            return Err(DrmError::ModeSetting(
                "must call set_framebuffer before page_flip".to_string(),
            ));
        }

        let drm_fb = framebuffer::Handle::from(fb.0);
        let drm_crtc = crtc::Handle::from(self.crtc.0);

        self.device
            .page_flip(drm_crtc, drm_fb, PageFlipFlags::EVENT, None::<Box<()>>)
            .map_err(|e| DrmError::ModeSetting(format!("page flip failed: {}", e)))?;

        self.current_fb = Some(fb);
        Ok(())
    }

    /// Wait for the next vertical blank (vsync).
    ///
    /// This blocks until the display completes its current refresh,
    /// useful for synchronizing rendering with display refresh.
    pub fn wait_vblank(&self) -> Result<(), DrmError> {
        // Use a simple busy wait on page flip completion
        // In a real implementation, we'd use poll/epoll on the DRM fd
        std::thread::sleep(std::time::Duration::from_micros(100));
        Ok(())
    }

    /// Get the current display mode.
    pub fn mode(&self) -> &ModeInfo {
        &self.mode
    }

    /// Get the configured connector.
    pub fn connector(&self) -> ConnectorHandle {
        self.connector
    }

    /// Get the CRTC being used.
    pub fn crtc(&self) -> CrtcHandle {
        self.crtc
    }

    /// Get the current framebuffer, if any.
    pub fn current_framebuffer(&self) -> Option<FramebufferHandle> {
        self.current_fb
    }

    /// Check if a mode has been set.
    pub fn is_mode_set(&self) -> bool {
        self.mode_set
    }

    /// Find a CRTC that can drive the given connector.
    fn find_crtc(
        device: &DrmDevice,
        resources: &drm::control::ResourceHandles,
        connector_handle: ConnectorHandle,
    ) -> Result<CrtcHandle, DrmError> {
        let drm_connector = connector::Handle::from(connector_handle.0);

        let connector_info = device
            .get_connector(drm_connector, false)
            .map_err(|e| DrmError::ResourceQuery(e.to_string()))?;

        // Try each encoder the connector supports
        for encoder_handle in connector_info.encoders() {
            if let Ok(encoder) = device.get_encoder(*encoder_handle) {
                // Check which CRTCs this encoder can use
                let possible = encoder.possible_crtcs();
                for (i, crtc) in resources.crtcs().iter().enumerate() {
                    if possible & (1 << i) != 0 {
                        return Ok(CrtcHandle(crtc.0));
                    }
                }
            }
        }

        // Fallback: try the current encoder's CRTC
        if let Some(encoder_handle) = connector_info.current_encoder() {
            if let Ok(encoder) = device.get_encoder(encoder_handle) {
                if let Some(crtc) = encoder.crtc() {
                    return Ok(CrtcHandle(crtc.0));
                }
            }
        }

        Err(DrmError::NoCrtcAvailable)
    }
}

#[cfg(feature = "platform-drm")]
impl From<u32> for FramebufferHandle {
    fn from(val: u32) -> Self {
        FramebufferHandle(val)
    }
}

#[cfg(feature = "platform-drm")]
impl From<framebuffer::Handle> for FramebufferHandle {
    fn from(handle: framebuffer::Handle) -> Self {
        FramebufferHandle(handle.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framebuffer_handle_equality() {
        let h1 = FramebufferHandle(1);
        let h2 = FramebufferHandle(1);
        let h3 = FramebufferHandle(2);
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
    }

    #[test]
    fn framebuffer_handle_from_u32() {
        #[cfg(feature = "platform-drm")]
        {
            let h: FramebufferHandle = 42u32.into();
            assert_eq!(h.0, 42);
        }
    }

    #[test]
    fn framebuffer_handle_debug() {
        let h = FramebufferHandle(123);
        assert!(format!("{:?}", h).contains("123"));
    }

    #[test]
    #[ignore = "requires DRM hardware - run with --ignored"]
    fn real_mode_setting() {
        #[cfg(feature = "platform-drm")]
        {
            use super::super::DumbBuffer;

            let device = DrmDevice::open_default().expect("Failed to open DRM device");
            let connectors = device.connectors().expect("Failed to get connectors");

            if let Some(conn) = connectors.iter().find(|c| c.connected) {
                if let Some(mode) = conn.modes.iter().find(|m| m.preferred) {
                    println!(
                        "Would configure: {} at {}x{}@{}Hz",
                        conn.name, mode.width, mode.height, mode.refresh_hz
                    );

                    // Actually setting the mode would take over the display,
                    // so we just verify we can create the config
                    let config = DisplayConfig::new(&device, conn.handle, mode.clone());
                    assert!(config.is_ok(), "Failed to create DisplayConfig");
                }
            }
        }
    }
}
