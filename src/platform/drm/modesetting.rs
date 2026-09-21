//! KMS (Kernel Mode Setting) for display configuration.
//!
//! This module handles configuring display outputs, including
//! resolution, refresh rate, and framebuffer presentation.

use super::device::{ConnectorHandle, CrtcHandle, DrmDevice, DrmError, ModeInfo};

use drm::control::{
    Device as ControlDevice, Event, PageFlipFlags, RawResourceHandle, connector, crtc, framebuffer,
};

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
    device: &'a DrmDevice,
    crtc: CrtcHandle,
    connector: ConnectorHandle,
    mode: ModeInfo,
    current_fb: Option<FramebufferHandle>,
    /// Whether a mode has been set (required before page flip).
    mode_set: bool,
    flip_pending: bool,
}

/// A handle to a framebuffer for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FramebufferHandle(pub(crate) u32);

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
            flip_pending: false,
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
        let drm_fb: framebuffer::Handle = drm_handle(fb.0, "framebuffer")?;
        let drm_connector: connector::Handle = drm_handle(self.connector.0, "connector")?;
        let drm_crtc: crtc::Handle = drm_handle(self.crtc.0, "CRTC")?;

        self.device
            .set_crtc(
                drm_crtc,
                Some(drm_fb),
                (0, 0),
                &[drm_connector],
                Some(self.mode.raw),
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

        self.wait_for_flip()?;

        let drm_fb: framebuffer::Handle = drm_handle(fb.0, "framebuffer")?;
        let drm_crtc: crtc::Handle = drm_handle(self.crtc.0, "CRTC")?;

        self.device
            .page_flip(drm_crtc, drm_fb, PageFlipFlags::EVENT, None)
            .map_err(|e| DrmError::ModeSetting(format!("page flip failed: {}", e)))?;

        self.current_fb = Some(fb);
        self.flip_pending = true;
        Ok(())
    }

    /// Block until the flip queued by [`page_flip`](Self::page_flip) has
    /// reached the display. Returns immediately when no flip is outstanding.
    ///
    /// The kernel rejects a second flip on a CRTC whose first is still
    /// queued, and the buffer being flipped away from stays on screen until
    /// the event arrives, so it must not be drawn into before this returns.
    ///
    /// The completion event is the frame clock on purpose. The vblank ioctls
    /// (`DRM_IOCTL_WAIT_VBLANK`, `CRTC_GET_SEQUENCE`) are not a substitute:
    /// nvidia-drm ships with `vblank=0` and answers both with `ENOTSUP`.
    pub fn wait_for_flip(&mut self) -> Result<(), DrmError> {
        while self.flip_pending {
            let events = self
                .device
                .receive_events()
                .map_err(|e| DrmError::ModeSetting(format!("reading DRM events failed: {}", e)))?;
            if events.into_iter().any(|e| matches!(e, Event::PageFlip(_))) {
                self.flip_pending = false;
            }
        }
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

    /// Forget that the mode was set, so the next frame goes through
    /// [`set_framebuffer`](Self::set_framebuffer) again.
    ///
    /// For a session resume: while another session held the seat it drove
    /// this CRTC with its own mode and buffer, and a page flip against the
    /// stale state is rejected or shows the wrong thing. Any flip still
    /// recorded as pending is forgotten too — its event was delivered, or
    /// never will be, while master was gone.
    pub fn invalidate(&mut self) {
        self.mode_set = false;
        self.flip_pending = false;
        self.current_fb = None;
    }

    /// Find a CRTC that can drive the given connector.
    fn find_crtc(
        device: &DrmDevice,
        resources: &drm::control::ResourceHandles,
        connector_handle: ConnectorHandle,
    ) -> Result<CrtcHandle, DrmError> {
        let drm_connector: connector::Handle = drm_handle(connector_handle.0, "connector")?;

        let connector_info = device
            .get_connector(drm_connector, false)
            .map_err(|e| DrmError::ResourceQuery(e.to_string()))?;

        // Try each encoder the connector supports
        for encoder_handle in connector_info.encoders() {
            if let Ok(encoder) = device.get_encoder(*encoder_handle)
                && let Some(crtc) = resources.filter_crtcs(encoder.possible_crtcs()).first()
            {
                return Ok(CrtcHandle(u32::from(*crtc)));
            }
        }

        // Fallback: try the current encoder's CRTC
        if let Some(encoder_handle) = connector_info.current_encoder()
            && let Ok(encoder) = device.get_encoder(encoder_handle)
            && let Some(crtc) = encoder.crtc()
        {
            return Ok(CrtcHandle(u32::from(crtc)));
        }

        Err(DrmError::NoCrtcAvailable)
    }
}

/// Rebuild a `drm` handle from its raw id. Kernel object ids are never zero,
/// so a zero can only come from a handle this crate did not hand out.
fn drm_handle<T: From<RawResourceHandle>>(raw: u32, what: &str) -> Result<T, DrmError> {
    drm::control::from_u32(raw)
        .ok_or_else(|| DrmError::ModeSetting(format!("{} handle is zero", what)))
}

impl From<u32> for FramebufferHandle {
    fn from(val: u32) -> Self {
        FramebufferHandle(val)
    }
}

impl From<framebuffer::Handle> for FramebufferHandle {
    fn from(handle: framebuffer::Handle) -> Self {
        FramebufferHandle(u32::from(handle))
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
        let h: FramebufferHandle = 42u32.into();
        assert_eq!(h.0, 42);
    }

    #[test]
    fn framebuffer_handle_debug() {
        let h = FramebufferHandle(123);
        assert!(format!("{:?}", h).contains("123"));
    }

    #[test]
    #[ignore = "requires DRM hardware - run with --ignored"]
    fn real_mode_setting() {
        let device = DrmDevice::open_default().expect("Failed to open DRM device");
        let connectors = device.connectors().expect("Failed to get connectors");

        if let Some(conn) = connectors.iter().find(|c| c.connected)
            && let Some(mode) = conn.modes.iter().find(|m| m.preferred)
        {
            println!(
                "Would configure: {} at {}x{}@{}Hz",
                conn.name, mode.width, mode.height, mode.refresh_hz
            );

            // Setting the mode would take over the display, so this only
            // verifies that a CRTC can be found for it.
            let config = DisplayConfig::new(&device, conn.handle, mode.clone());
            assert!(config.is_ok(), "Failed to create DisplayConfig");
        }
    }
}
