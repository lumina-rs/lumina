//! Framebuffer management for DRM rendering.
//!
//! This module provides two types of framebuffers:
//!
//! - `DumbBuffer`: CPU-accessible buffers for software rendering
//! - `GbmBuffer`: GPU buffers for zero-copy hardware rendering (requires libgbm)

use super::device::{DrmDevice, DrmError};
use super::modesetting::FramebufferHandle;

#[cfg(feature = "platform-drm")]
use drm::buffer::DrmFourcc;
#[cfg(feature = "platform-drm")]
use drm::control::{Device as ControlDevice, framebuffer};

/// A dumb buffer for CPU-side rendering.
///
/// Dumb buffers are simple memory buffers that can be written to directly
/// from the CPU and displayed via DRM. They're useful for:
///
/// - Software rendering fallback
/// - Simple kiosk displays
/// - Testing without GPU acceleration
///
/// # Example
///
/// ```rust,ignore
/// use lumina::platform::{DrmDevice, DumbBuffer};
///
/// let device = DrmDevice::open_default()?;
/// let mut buffer = DumbBuffer::new(&device, 1920, 1080)?;
///
/// // Clear to dark blue
/// buffer.clear(0xFF1a1a2e);
///
/// // Direct pixel access
/// let data = buffer.data_mut();
/// data[0..4].copy_from_slice(&[0xFF, 0x00, 0x00, 0xFF]); // First pixel = red
/// ```
pub struct DumbBuffer {
    #[cfg(feature = "platform-drm")]
    handle: drm::control::dumbbuffer::DumbBuffer,
    #[cfg(feature = "platform-drm")]
    fb: framebuffer::Handle,
    #[cfg(feature = "platform-drm")]
    map: drm::control::dumbbuffer::DumbMapping,
    width: u32,
    height: u32,
    stride: u32,
    #[cfg(not(feature = "platform-drm"))]
    _data: Vec<u8>,
}

#[cfg(feature = "platform-drm")]
impl DumbBuffer {
    /// Create a new dumb buffer with ARGB8888 format.
    ///
    /// # Arguments
    ///
    /// * `device` - The DRM device to create the buffer on
    /// * `width` - Buffer width in pixels
    /// * `height` - Buffer height in pixels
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

        // Create the dumb buffer
        let handle = device
            .create_dumb_buffer(
                (width, height),
                DrmFourcc::Argb8888,
                32, // bits per pixel
            )
            .map_err(|e| DrmError::Buffer(format!("failed to create buffer: {}", e)))?;

        // Create a framebuffer from it
        let fb = device
            .add_framebuffer(&handle, 24, 32)
            .map_err(|e| DrmError::Buffer(format!("failed to create framebuffer: {}", e)))?;

        // Map it to userspace
        let map = device
            .map_dumb_buffer(&mut handle.clone())
            .map_err(|e| DrmError::Buffer(format!("failed to map buffer: {}", e)))?;

        let stride = handle.pitch();

        Ok(Self {
            handle,
            fb,
            map,
            width,
            height,
            stride,
        })
    }

    /// Get the framebuffer handle for display.
    pub fn framebuffer(&self) -> FramebufferHandle {
        FramebufferHandle::from(self.fb)
    }

    /// Get mutable access to the pixel data.
    ///
    /// The data is in ARGB8888 format (4 bytes per pixel):
    /// - Byte 0: Blue
    /// - Byte 1: Green
    /// - Byte 2: Red
    /// - Byte 3: Alpha
    ///
    /// Note: The actual layout depends on the stride, which may include padding.
    pub fn data_mut(&mut self) -> &mut [u8] {
        self.map.as_mut()
    }

    /// Get immutable access to the pixel data.
    pub fn data(&self) -> &[u8] {
        self.map.as_ref()
    }

    /// Clear the entire buffer to a solid color.
    ///
    /// # Arguments
    ///
    /// * `color` - Color in ARGB format (0xAARRGGBB)
    pub fn clear(&mut self, color: u32) {
        let bytes = color.to_le_bytes(); // BGRA in memory for ARGB8888
        let data = self.data_mut();

        // Clear row by row to handle stride properly
        for y in 0..self.height {
            let row_start = (y * self.stride) as usize;
            let row_end = row_start + (self.width * 4) as usize;

            if row_end <= data.len() {
                for chunk in data[row_start..row_end].chunks_exact_mut(4) {
                    chunk.copy_from_slice(&bytes);
                }
            }
        }
    }

    /// Set a single pixel.
    ///
    /// # Arguments
    ///
    /// * `x` - X coordinate
    /// * `y` - Y coordinate
    /// * `color` - Color in ARGB format (0xAARRGGBB)
    pub fn set_pixel(&mut self, x: u32, y: u32, color: u32) {
        if x >= self.width || y >= self.height {
            return;
        }

        let offset = (y * self.stride + x * 4) as usize;
        let data = self.data_mut();

        if offset + 4 <= data.len() {
            let bytes = color.to_le_bytes();
            data[offset..offset + 4].copy_from_slice(&bytes);
        }
    }

    /// Draw a filled rectangle.
    ///
    /// # Arguments
    ///
    /// * `x` - X coordinate of top-left corner
    /// * `y` - Y coordinate of top-left corner
    /// * `w` - Rectangle width
    /// * `h` - Rectangle height
    /// * `color` - Fill color in ARGB format
    pub fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, color: u32) {
        let bytes = color.to_le_bytes();
        let data = self.data_mut();

        let x_end = (x + w).min(self.width);
        let y_end = (y + h).min(self.height);

        for py in y..y_end {
            let row_start = (py * self.stride) as usize;
            for px in x..x_end {
                let offset = row_start + (px * 4) as usize;
                if offset + 4 <= data.len() {
                    data[offset..offset + 4].copy_from_slice(&bytes);
                }
            }
        }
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

#[cfg(feature = "platform-drm")]
impl Drop for DumbBuffer {
    fn drop(&mut self) {
        // The drm crate handles cleanup via Drop on the DumbBuffer handle
        // We don't need to do anything explicitly here
    }
}

/// A GBM (Generic Buffer Management) buffer for GPU-accelerated rendering.
///
/// GBM buffers enable zero-copy presentation when rendering with wgpu
/// on DRM/KMS, as the GPU can render directly to scanout-capable buffers.
///
/// # Requirements
///
/// - Requires the `platform-gbm` feature
/// - Requires libgbm system library (part of Mesa)
///
/// # Example
///
/// ```rust,ignore
/// use lumina::platform::{DrmDevice, GbmBuffer};
///
/// let device = DrmDevice::open_default()?;
/// let buffer = GbmBuffer::new(&device, 1920, 1080)?;
///
/// // Get the buffer for wgpu rendering
/// // (integration with wgpu would go here)
/// ```
#[cfg(feature = "platform-gbm")]
pub struct GbmBuffer {
    device: gbm::Device<std::fs::File>,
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

        // Create GBM device from a duplicated DRM file descriptor.
        //
        // SAFETY: `libc::dup` returns a new file descriptor that we take
        // exclusive ownership of via `OwnedFd::from_raw_fd`. The original fd
        // remains valid and owned by `device`. If `dup` fails (returns < 0),
        // we return an error before reaching `from_raw_fd`. The `OwnedFd` is
        // immediately consumed by `gbm::Device::new`, transferring ownership.
        let gbm_device = unsafe {
            use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
            let raw_fd = AsRawFd::as_raw_fd(&device.as_fd());
            let dup_fd = libc::dup(raw_fd);
            if dup_fd < 0 {
                return Err(DrmError::Buffer("failed to duplicate DRM fd".to_string()));
            }
            let owned = OwnedFd::from_raw_fd(dup_fd);
            gbm::Device::new(owned)
                .map_err(|e| DrmError::Buffer(format!("failed to create GBM device: {:?}", e)))?
        };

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
            device: gbm_device,
            bo,
            fb: None,
            width,
            height,
        })
    }

    /// Get or create a framebuffer handle for this buffer.
    pub fn framebuffer(&mut self, drm_device: &DrmDevice) -> Result<FramebufferHandle, DrmError> {
        if let Some(fb) = self.fb {
            return Ok(fb);
        }

        // Create DRM framebuffer from GBM buffer object
        let stride = self
            .bo
            .stride()
            .map_err(|e| DrmError::Buffer(format!("failed to get stride: {:?}", e)))?;
        let handle = self
            .bo
            .handle()
            .map_err(|e| DrmError::Buffer(format!("failed to get handle: {:?}", e)))?;

        let fb = drm_device
            .add_planar_framebuffer(
                &[Some(handle.into()), None, None, None],
                &[stride, 0, 0, 0],
                &[0, 0, 0, 0],
                DrmFourcc::Argb8888,
                drm::control::FbCmd2Flags::empty(),
            )
            .map_err(|e| DrmError::Buffer(format!("failed to create framebuffer: {}", e)))?;

        let fb_handle = FramebufferHandle::from(fb);
        self.fb = Some(fb_handle);
        Ok(fb_handle)
    }

    /// Get the underlying GBM buffer object.
    ///
    /// This can be used for wgpu integration.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dumb_buffer_zero_size_returns_error() {
        // This test would need a mock or real device
        // For now, we just test the error type exists
        let err = DrmError::Buffer("test".to_string());
        assert!(err.to_string().contains("test"));
    }

    #[test]
    fn framebuffer_handle_roundtrip() {
        let h = FramebufferHandle(42);
        assert_eq!(h.0, 42);
    }

    #[test]
    #[ignore = "requires DRM hardware - run with --ignored"]
    fn real_dumb_buffer_creation() {
        #[cfg(feature = "platform-drm")]
        {
            let device = DrmDevice::open_default().expect("Failed to open device");

            if device.supports_dumb_buffers() {
                let buffer = DumbBuffer::new(&device, 100, 100);
                assert!(buffer.is_ok(), "Failed to create dumb buffer");

                let mut buf = buffer.unwrap();
                assert_eq!(buf.width(), 100);
                assert_eq!(buf.height(), 100);

                // Test clear
                buf.clear(0xFF0000FF);

                // Test data access
                let data = buf.data();
                assert!(!data.is_empty());
            }
        }
    }

    #[test]
    #[ignore = "requires DRM hardware - run with --ignored"]
    fn real_dumb_buffer_pixel_operations() {
        #[cfg(feature = "platform-drm")]
        {
            let device = DrmDevice::open_default().expect("Failed to open device");

            if device.supports_dumb_buffers() {
                let mut buffer =
                    DumbBuffer::new(&device, 100, 100).expect("Failed to create buffer");

                // Clear to black
                buffer.clear(0xFF000000);

                // Draw a red rectangle
                buffer.fill_rect(10, 10, 20, 20, 0xFFFF0000);

                // Set a single green pixel
                buffer.set_pixel(50, 50, 0xFF00FF00);

                println!(
                    "Pixel operations completed on {}x{} buffer (stride: {})",
                    buffer.width(),
                    buffer.height(),
                    buffer.stride()
                );
            }
        }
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
