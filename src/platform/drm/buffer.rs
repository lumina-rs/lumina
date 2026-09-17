//! Framebuffer management for DRM rendering.
//!
//! This module provides two types of framebuffers:
//!
//! - `DumbBuffer`: CPU-accessible buffers, written through a [`FrameMut`]
//! - `GbmBuffer`: GPU buffers for zero-copy hardware rendering (requires libgbm)

use super::device::{DrmDevice, DrmError};
use super::modesetting::FramebufferHandle;

use drm::buffer::{Buffer, DrmFourcc};
use drm::control::{Device as ControlDevice, framebuffer};

const BYTES_PER_PIXEL: usize = 4;

/// A CPU-writable scanout buffer in XRGB8888.
///
/// Dumb buffers are plain memory the display controller can scan out. They
/// carry frames the GPU rendered and the CPU read back, and they work on
/// every KMS driver, including ones with no render node.
///
/// Pixels are reached through [`DumbBuffer::with_frame`], which maps the
/// buffer for the duration of one closure.
///
/// # Example
///
/// ```rust,ignore
/// use lumina::platform::{DrmDevice, DumbBuffer};
///
/// let device = DrmDevice::open_default()?;
/// let mut buffer = DumbBuffer::new(&device, 1920, 1080)?;
/// buffer.with_frame(&device, |frame| frame.clear(0xFF1a1a2e))?;
/// ```
pub struct DumbBuffer {
    handle: drm::control::dumbbuffer::DumbBuffer,
    fb: framebuffer::Handle,
    width: u32,
    height: u32,
    stride: u32,
}

impl DumbBuffer {
    /// Create a new XRGB8888 dumb buffer and register it as a framebuffer.
    ///
    /// # Errors
    ///
    /// Returns `DrmError::Buffer` if buffer creation fails.
    /// Returns `DrmError::UnsupportedCapability` if dumb buffers aren't supported.
    pub fn new(device: &DrmDevice, width: u32, height: u32) -> Result<Self, DrmError> {
        if width == 0 || height == 0 {
            return Err(DrmError::Buffer(
                "buffer dimensions must be non-zero".to_string(),
            ));
        }

        if !device.supports_dumb_buffers() {
            return Err(DrmError::UnsupportedCapability("dumb buffers".to_string()));
        }

        let handle = device
            .create_dumb_buffer((width, height), DrmFourcc::Xrgb8888, 32)
            .map_err(|e| DrmError::Buffer(format!("failed to create buffer: {}", e)))?;

        let fb = match device.add_framebuffer(&handle, 24, 32) {
            Ok(fb) => fb,
            Err(e) => {
                // Best effort: the creation error is the one worth reporting.
                let _ = device.destroy_dumb_buffer(handle);
                return Err(DrmError::Buffer(format!(
                    "failed to create framebuffer: {}",
                    e
                )));
            }
        };

        let stride = handle.pitch();

        Ok(Self {
            handle,
            fb,
            width,
            height,
            stride,
        })
    }

    /// Get the framebuffer handle for display.
    pub fn framebuffer(&self) -> FramebufferHandle {
        FramebufferHandle::from(self.fb)
    }

    /// Map the buffer and hand its pixels to `draw`.
    ///
    /// The mapping lives only for the call: a mapping borrows the buffer, so
    /// it cannot be stored beside it.
    ///
    /// # Errors
    ///
    /// Returns `DrmError::Buffer` if the kernel refuses the mapping.
    pub fn with_frame<R>(
        &mut self,
        device: &DrmDevice,
        draw: impl FnOnce(&mut FrameMut<'_>) -> R,
    ) -> Result<R, DrmError> {
        let (width, height, stride) = (self.width, self.height, self.stride);
        let mut map = device
            .map_dumb_buffer(&mut self.handle)
            .map_err(|e| DrmError::Buffer(format!("failed to map buffer: {}", e)))?;
        let mut frame = FrameMut::new(map.as_mut(), width, height, stride).ok_or_else(|| {
            DrmError::Buffer("mapping is smaller than the buffer it maps".to_string())
        })?;
        Ok(draw(&mut frame))
    }

    /// Release the framebuffer and the buffer's memory.
    ///
    /// The kernel frees both when the device closes, so this only matters to
    /// a process that replaces buffers while it runs (a mode change).
    ///
    /// # Errors
    ///
    /// Returns `DrmError::Buffer` if the kernel refuses either release.
    pub fn destroy(self, device: &DrmDevice) -> Result<(), DrmError> {
        device
            .destroy_framebuffer(self.fb)
            .map_err(|e| DrmError::Buffer(format!("failed to destroy framebuffer: {}", e)))?;
        device
            .destroy_dumb_buffer(self.handle)
            .map_err(|e| DrmError::Buffer(format!("failed to destroy buffer: {}", e)))
    }

    /// Get buffer width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Get buffer height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Get row stride in bytes.
    pub fn stride(&self) -> u32 {
        self.stride
    }
}

/// Mutable view of one XRGB8888 frame.
///
/// XRGB8888 is a little-endian `0xXXRRGGBB` word, so each pixel sits in
/// memory as blue, green, red, unused. Rows are `stride` bytes apart, which
/// may exceed `width * 4`; the padding is never written.
pub struct FrameMut<'a> {
    data: &'a mut [u8],
    width: usize,
    height: usize,
    stride: usize,
}

impl<'a> FrameMut<'a> {
    /// View `data` as a `width` x `height` frame with rows `stride` bytes apart.
    ///
    /// Returns `None` if a row is narrower than its pixels or `data` cannot
    /// hold every row.
    pub fn new(data: &'a mut [u8], width: u32, height: u32, stride: u32) -> Option<Self> {
        let (width, height, stride) = (width as usize, height as usize, stride as usize);
        let row_bytes = width.checked_mul(BYTES_PER_PIXEL)?;
        let needed = match height.checked_sub(1) {
            Some(full_rows) => full_rows.checked_mul(stride)?.checked_add(row_bytes)?,
            None => 0,
        };
        (stride >= row_bytes && data.len() >= needed).then_some(Self {
            data,
            width,
            height,
            stride,
        })
    }

    /// The pixels of row `y`, without stride padding.
    fn row_mut(&mut self, y: usize) -> Option<&mut [u8]> {
        let start = y.checked_mul(self.stride)?;
        let end = start.checked_add(self.width * BYTES_PER_PIXEL)?;
        self.data.get_mut(start..end)
    }

    /// Fill the frame with `color` (`0xAARRGGBB`; alpha is ignored by scanout).
    pub fn clear(&mut self, color: u32) {
        self.fill_rect(0, 0, self.width as u32, self.height as u32, color);
    }

    /// Set one pixel. Coordinates outside the frame are ignored.
    pub fn set_pixel(&mut self, x: u32, y: u32, color: u32) {
        self.fill_rect(x, y, 1, 1, color);
    }

    /// Fill a rectangle, clipped to the frame.
    pub fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, color: u32) {
        let bytes = color.to_le_bytes();
        let x_start = (x as usize).min(self.width);
        let x_end = (x as usize).saturating_add(w as usize).min(self.width);
        let y_end = (y as usize).saturating_add(h as usize).min(self.height);

        for py in y as usize..y_end {
            let Some(row) = self.row_mut(py) else { return };
            let Some(span) = row.get_mut(x_start * BYTES_PER_PIXEL..x_end * BYTES_PER_PIXEL) else {
                return;
            };
            for pixel in span.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
                *pixel = bytes;
            }
        }
    }

    /// Copy a tightly packed RGBA8 image (a GPU readback) into the frame,
    /// reordering each pixel to XRGB8888's blue-green-red byte order.
    ///
    /// # Errors
    ///
    /// Returns `DrmError::Buffer` unless `rgba` holds exactly one frame.
    pub fn copy_from_rgba(&mut self, rgba: &[u8]) -> Result<(), DrmError> {
        let row_bytes = self.width * BYTES_PER_PIXEL;
        if rgba.len() != row_bytes * self.height {
            return Err(DrmError::Buffer(format!(
                "RGBA image is {} bytes, a {}x{} frame needs {}",
                rgba.len(),
                self.width,
                self.height,
                row_bytes * self.height
            )));
        }
        if row_bytes == 0 {
            return Ok(());
        }

        for (y, src_row) in rgba.chunks_exact(row_bytes).enumerate() {
            let Some(dst_row) = self.row_mut(y) else {
                break;
            };
            let (dst_pixels, _) = dst_row.as_chunks_mut::<BYTES_PER_PIXEL>();
            let (src_pixels, _) = src_row.as_chunks::<BYTES_PER_PIXEL>();
            for (dst, [r, g, b, _]) in dst_pixels.iter_mut().zip(src_pixels) {
                *dst = [*b, *g, *r, 0xFF];
            }
        }
        Ok(())
    }

    /// Frame width in pixels.
    pub fn width(&self) -> u32 {
        self.width as u32
    }

    /// Frame height in pixels.
    pub fn height(&self) -> u32 {
        self.height as u32
    }
}

/// A GBM (Generic Buffer Management) buffer: GPU memory the display
/// controller can scan out.
///
/// This is the allocation half of zero-copy presentation. The other half,
/// rendering into it with wgpu, needs wgpu's `SurfaceTargetUnsafe::Drm` and
/// so an `unsafe` block, which this crate does not have;
/// [`DrmPresenter`](super::DrmPresenter) presents by copy instead.
///
/// # Requirements
///
/// - Requires the `platform-gbm` feature
/// - Requires the libgbm system library (part of Mesa)
/// - The device must support PRIME, which is how the buffer reaches KMS
#[cfg(feature = "platform-gbm")]
pub struct GbmBuffer {
    bo: gbm::BufferObject<()>,
    fb: Option<FramebufferHandle>,
    width: u32,
    height: u32,
}

#[cfg(feature = "platform-gbm")]
impl GbmBuffer {
    /// Create a new GBM buffer suitable for scanout.
    ///
    /// # Arguments
    ///
    /// * `device` - The DRM device
    /// * `width` - Buffer width in pixels
    /// * `height` - Buffer height in pixels
    ///
    /// # Errors
    ///
    /// Returns `DrmError::Buffer` if buffer creation fails.
    pub fn new(device: &DrmDevice, width: u32, height: u32) -> Result<Self, DrmError> {
        use gbm::{BufferObjectFlags, Format};

        if width == 0 || height == 0 {
            return Err(DrmError::Buffer(
                "buffer dimensions must be non-zero".to_string(),
            ));
        }

        use std::os::unix::io::AsFd;

        // GBM owns its descriptor, so it gets a duplicate of the device's.
        let fd = device
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| DrmError::Buffer(format!("failed to duplicate DRM fd: {}", e)))?;
        let gbm_device = gbm::Device::new(fd)
            .map_err(|e| DrmError::Buffer(format!("failed to create GBM device: {:?}", e)))?;

        // Create a buffer object
        let bo = gbm_device
            .create_buffer_object::<()>(
                width,
                height,
                Format::Argb8888,
                BufferObjectFlags::SCANOUT | BufferObjectFlags::RENDERING,
            )
            .map_err(|e| DrmError::Buffer(format!("failed to create GBM buffer: {:?}", e)))?;

        Ok(Self {
            bo,
            fb: None,
            width,
            height,
        })
    }

    /// Get or create a framebuffer handle for this buffer.
    pub fn framebuffer(&mut self, drm_device: &DrmDevice) -> Result<FramebufferHandle, DrmError> {
        use std::os::unix::io::AsFd;

        if let Some(fb) = self.fb {
            return Ok(fb);
        }

        // A GEM handle is only reachable through libgbm's C union, so the
        // buffer comes across as a dma-buf instead. Importing it on the device
        // that allocated it yields that same GEM handle.
        let dma_buf = self
            .bo
            .fd()
            .map_err(|e| DrmError::Buffer(format!("failed to export GBM buffer: {:?}", e)))?;
        let handle = drm_device
            .prime_fd_to_buffer(dma_buf.as_fd())
            .map_err(|e| DrmError::Buffer(format!("failed to import GBM buffer: {}", e)))?;

        let planes = ScanoutPlane {
            size: (self.width, self.height),
            pitch: self.bo.stride(),
            handle,
        };
        let fb = drm_device
            .add_planar_framebuffer(&planes, drm::control::FbCmd2Flags::empty())
            .map_err(|e| DrmError::Buffer(format!("failed to create framebuffer: {}", e)))?;

        let fb_handle = FramebufferHandle::from(fb);
        self.fb = Some(fb_handle);
        Ok(fb_handle)
    }

    /// Get the underlying GBM buffer object.
    pub fn buffer_object(&self) -> &gbm::BufferObject<()> {
        &self.bo
    }

    /// Get buffer width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Get buffer height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }
}

/// One ARGB8888 plane described in `drm`'s own terms. `gbm` implements the
/// `PlanarBuffer` of the older `drm` it depends on, which this crate's `drm`
/// does not accept.
#[cfg(feature = "platform-gbm")]
struct ScanoutPlane {
    size: (u32, u32),
    pitch: u32,
    handle: drm::buffer::Handle,
}

#[cfg(feature = "platform-gbm")]
impl drm::buffer::PlanarBuffer for ScanoutPlane {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn format(&self) -> DrmFourcc {
        DrmFourcc::Argb8888
    }

    /// The buffer is allocated without an explicit modifier, and
    /// `add_planar_framebuffer` panics on a modifier it was not flagged for.
    fn modifier(&self) -> Option<drm::buffer::DrmModifier> {
        None
    }

    fn pitches(&self) -> [u32; 4] {
        [self.pitch, 0, 0, 0]
    }

    fn handles(&self) -> [Option<drm::buffer::Handle>; 4] {
        [Some(self.handle), None, None, None]
    }

    fn offsets(&self) -> [u32; 4] {
        [0; 4]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x2 frame whose rows are 12 bytes apart: 8 of pixels, 4 of padding.
    fn padded_frame(data: &mut [u8]) -> FrameMut<'_> {
        FrameMut::new(data, 2, 2, 12).expect("20 bytes hold a 2x2 frame at stride 12")
    }

    #[test]
    fn copy_from_rgba_writes_blue_green_red_and_skips_stride_padding() {
        let mut data = [0xEE; 24];
        let rgba = [
            1, 2, 3, 4, 5, 6, 7, 8, //
            9, 10, 11, 12, 13, 14, 15, 16,
        ];
        padded_frame(&mut data).copy_from_rgba(&rgba).unwrap();

        assert_eq!(data[0..8], [3, 2, 1, 0xFF, 7, 6, 5, 0xFF]);
        assert_eq!(data[8..12], [0xEE; 4], "row padding is untouched");
        assert_eq!(data[12..20], [11, 10, 9, 0xFF, 15, 14, 13, 0xFF]);
        assert_eq!(data[20..24], [0xEE; 4]);
    }

    #[test]
    fn copy_from_rgba_matches_the_xrgb_word_scanout_reads() {
        let mut data = [0; 4];
        let mut frame = FrameMut::new(&mut data, 1, 1, 4).unwrap();
        frame.copy_from_rgba(&[0x11, 0x22, 0x33, 0x44]).unwrap();
        assert_eq!(u32::from_le_bytes(data), 0xFF11_2233);
    }

    #[test]
    fn copy_from_rgba_rejects_a_wrong_sized_image() {
        let mut data = [0; 24];
        let err = padded_frame(&mut data).copy_from_rgba(&[0; 12]);
        assert!(matches!(err, Err(DrmError::Buffer(_))));
    }

    #[test]
    fn fill_rect_clips_to_the_frame() {
        let mut data = [0; 24];
        padded_frame(&mut data).fill_rect(1, 1, u32::MAX, u32::MAX, 0xFFAA_BBCC);
        assert_eq!(data[0..12], [0; 12]);
        assert_eq!(data[12..16], [0; 4]);
        assert_eq!(data[16..20], [0xCC, 0xBB, 0xAA, 0xFF]);
        assert_eq!(data[20..24], [0; 4]);
    }

    #[test]
    fn fill_rect_outside_the_frame_writes_nothing() {
        let mut data = [0; 24];
        padded_frame(&mut data).fill_rect(2, 0, 5, 5, 0xFFFF_FFFF);
        padded_frame(&mut data).set_pixel(0, 2, 0xFFFF_FFFF);
        assert_eq!(data, [0; 24]);
    }

    #[test]
    fn clear_fills_every_pixel() {
        let mut data = [0; 24];
        padded_frame(&mut data).clear(0x0001_0203);
        assert_eq!(data[0..8], [3, 2, 1, 0, 3, 2, 1, 0]);
        assert_eq!(data[12..20], [3, 2, 1, 0, 3, 2, 1, 0]);
    }

    #[test]
    fn frame_rejects_short_data_and_narrow_stride() {
        assert!(FrameMut::new(&mut [0; 19], 2, 2, 12).is_none());
        assert!(FrameMut::new(&mut [0; 64], 2, 2, 7).is_none());
        assert!(FrameMut::new(&mut [], 0, 0, 0).is_some());
    }

    #[test]
    #[ignore = "requires DRM hardware - run with --ignored"]
    fn real_dumb_buffer_roundtrip() {
        let device = DrmDevice::open_default().expect("Failed to open device");
        if !device.supports_dumb_buffers() {
            return;
        }

        let mut buffer = DumbBuffer::new(&device, 100, 100).expect("Failed to create buffer");
        assert_eq!((buffer.width(), buffer.height()), (100, 100));
        assert!(buffer.stride() >= 400);

        buffer
            .with_frame(&device, |frame| {
                frame.clear(0xFF00_0000);
                frame.fill_rect(10, 10, 20, 20, 0xFFFF_0000);
            })
            .expect("Failed to map buffer");
        buffer.destroy(&device).expect("Failed to destroy buffer");
    }

    #[test]
    #[ignore = "requires GBM library - run with --ignored"]
    #[cfg(feature = "platform-gbm")]
    fn real_gbm_buffer_creation() {
        let device = DrmDevice::open_default().expect("Failed to open device");
        let buffer = GbmBuffer::new(&device, 100, 100);

        assert!(
            buffer.is_ok(),
            "Failed to create GBM buffer: {:?}",
            buffer.err()
        );

        let buf = buffer.unwrap();
        assert_eq!(buf.width(), 100);
        assert_eq!(buf.height(), 100);
    }
}
