//! Presents GPU-rendered frames on a DRM display by copy.

use super::buffer::DumbBuffer;
use super::device::{ConnectorHandle, DrmDevice, DrmError, ModeInfo};
use super::modesetting::DisplayConfig;

/// Double-buffered scanout of RGBA frames read back from the GPU.
///
/// Each [`present_rgba`](Self::present_rgba) copies one frame into the buffer
/// that is off screen and flips to it at the next vertical blank, so the
/// display never shows a half-written frame.
///
/// # Example
///
/// ```rust,ignore
/// let mut presenter = DrmPresenter::new(&device, connector.handle, mode.clone())?;
/// let (width, height) = presenter.size();
/// // A display presents what it drew: report dropped content, don't fail on
/// // it. Building the pipelines up front keeps any frame from waiting on one.
/// let config = HeadlessConfig::new(width, height)
///     .report_dropped()
///     .prewarm(PipelineSet::standard());
/// let mut gpu = pollster::block_on(HeadlessContext::new(config))?;
///
/// loop {
///     let rgba = gpu.render_view_tree(&tree, wgpu::Color::BLACK)?;
///     presenter.present_rgba(&rgba)?;
/// }
/// ```
pub struct DrmPresenter<'a> {
    device: &'a DrmDevice,
    display: DisplayConfig<'a>,
    buffers: [DumbBuffer; 2],
    back: usize,
}

impl<'a> DrmPresenter<'a> {
    /// Allocate both buffers for `mode` on `connector`. The display is not
    /// touched until the first frame is presented.
    ///
    /// # Errors
    ///
    /// Returns `DrmError::NoCrtcAvailable` if nothing can drive the
    /// connector, and the [`DumbBuffer::new`] errors.
    pub fn new(
        device: &'a DrmDevice,
        connector: ConnectorHandle,
        mode: ModeInfo,
    ) -> Result<Self, DrmError> {
        let (width, height) = (mode.width, mode.height);
        let display = DisplayConfig::new(device, connector, mode)?;
        let buffers = [
            DumbBuffer::new(device, width, height)?,
            DumbBuffer::new(device, width, height)?,
        ];
        Ok(Self {
            device,
            display,
            buffers,
            back: 0,
        })
    }

    /// Make the next frame a full mode set rather than a page flip.
    ///
    /// Call this when the session resumes after a VT switch: the other
    /// session changed the CRTC while it held the seat.
    pub fn require_mode_set(&mut self) {
        self.display.invalidate();
    }

    /// Frame size in pixels: the size of the image `present_rgba` expects.
    pub fn size(&self) -> (u32, u32) {
        let mode = self.display.mode();
        (mode.width, mode.height)
    }

    /// Show one tightly packed RGBA8 frame.
    ///
    /// Blocks until the previous frame's flip has landed, which paces the
    /// caller to the display's refresh rate.
    ///
    /// # Errors
    ///
    /// Returns `DrmError::Buffer` if `rgba` is not exactly one frame, and
    /// `DrmError::ModeSetting` if the kernel rejects the mode set or flip.
    pub fn present_rgba(&mut self, rgba: &[u8]) -> Result<(), DrmError> {
        // Until the flip lands, the back buffer is the one on screen.
        self.display.wait_for_flip()?;

        let Some(buffer) = self.buffers.get_mut(self.back) else {
            return Err(DrmError::Buffer("no back buffer".to_string()));
        };
        buffer.with_frame(self.device, |frame| frame.copy_from_rgba(rgba))??;
        let fb = buffer.framebuffer();

        if self.display.is_mode_set() {
            self.display.page_flip(fb)?;
        } else {
            self.display.set_framebuffer(fb)?;
        }
        self.back = (self.back + 1) % self.buffers.len();
        Ok(())
    }
}
