//! GPU texture readback utilities.
//!
//! This module provides functionality to read texture data back from the GPU
//! to CPU memory, primarily for testing and screenshot capture.

use std::sync::mpsc;

/// Errors that can occur during texture readback.
#[derive(Debug, thiserror::Error)]
pub enum ReadbackError {
    /// Failed to map the staging buffer for reading.
    #[error("Buffer mapping failed: {0}")]
    BufferMapFailed(#[from] wgpu::BufferAsyncError),

    /// The mapped staging buffer could not be read back.
    #[error("Mapped range unavailable: {0}")]
    MappedRange(#[from] wgpu::MapRangeError),

    /// The internal channel was closed unexpectedly.
    #[error("Internal channel closed before mapping completed")]
    ChannelClosed,
}

/// Reads texture contents back to CPU memory.
///
/// This struct manages a staging buffer for efficient texture readback.
/// The workflow is:
/// 1. Create a `TextureReadback` for your texture dimensions
/// 2. Call `copy_texture_to_buffer` to queue the copy
/// 3. Submit the command buffer
/// 4. Call `read_pixels_blocking` to get the data
pub struct TextureReadback {
    staging_buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    bytes_per_pixel: u32,
    bytes_per_row: u32,
    padded_bytes_per_row: u32,
}

impl TextureReadback {
    /// Creates a readback buffer for an 8-bit four-channel texture (RGBA8 or
    /// BGRA8, 4 bytes per pixel).
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        Self::with_bytes_per_pixel(device, width, height, 4)
    }

    /// Creates a readback buffer for a texture whose texels are
    /// `bytes_per_pixel` wide — 8 for `Rgba16Float`, 4 for the 8-bit and
    /// `Rgb10a2Unorm` formats. The bytes come back exactly as the texture
    /// stores them; decoding is the caller's.
    pub fn with_bytes_per_pixel(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        bytes_per_pixel: u32,
    ) -> Self {
        let bytes_per_row = width * bytes_per_pixel;

        // wgpu requires rows to be aligned to 256 bytes
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = bytes_per_row.div_ceil(align) * align;

        let buffer_size = (padded_bytes_per_row * height) as u64;

        let staging_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Texture Readback Buffer"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Self {
            staging_buffer,
            width,
            height,
            bytes_per_pixel,
            bytes_per_row,
            padded_bytes_per_row,
        }
    }

    /// Queues a copy from the texture to the staging buffer.
    ///
    /// Call this before submitting the command encoder.
    pub fn copy_texture_to_buffer(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
    ) {
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.staging_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Maps the staging buffer and returns the texture's bytes, row padding
    /// removed, in the texture's own format.
    ///
    /// This is a blocking operation that waits for the GPU to complete.
    /// Call this after submitting the command buffer with `copy_texture_to_buffer`.
    ///
    /// # Errors
    ///
    /// Returns [`ReadbackError::BufferMapFailed`] if the GPU buffer mapping fails.
    /// Returns [`ReadbackError::ChannelClosed`] if the internal synchronization fails.
    pub fn read_pixels_blocking(&self, device: &wgpu::Device) -> Result<Vec<u8>, ReadbackError> {
        let buffer_slice = self.staging_buffer.slice(..);

        // Use a channel to wait for the mapping
        let (tx, rx) = mpsc::channel();
        buffer_slice.map_async(wgpu::MapMode::Read, move |result| {
            // Ignore send error - receiver might have been dropped if caller gave up
            let _ = tx.send(result);
        });

        // Poll the device until mapping completes
        let _ = device.poll(wgpu::PollType::wait_indefinitely());

        // Wait for the result
        let map_result = rx.recv().map_err(|_| ReadbackError::ChannelClosed)?;
        map_result?;

        // Read the data
        let data = buffer_slice.get_mapped_range()?;

        // Remove row padding if present
        let mut pixels =
            Vec::with_capacity((self.width * self.height * self.bytes_per_pixel) as usize);
        for row in 0..self.height {
            let start = (row * self.padded_bytes_per_row) as usize;
            let end = start + self.bytes_per_row as usize;
            pixels.extend_from_slice(&data[start..end]);
        }

        drop(data);
        self.staging_buffer.unmap();

        Ok(pixels)
    }

    /// Returns the dimensions this readback was created for.
    #[inline]
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn row_alignment_calculation() {
        // Test that row alignment is calculated correctly
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

        // 100 pixels * 4 bytes = 400 bytes, needs padding to 512 (256 aligned)
        let width = 100u32;
        let bytes_per_row = width * 4;
        let padded = bytes_per_row.div_ceil(align) * align;
        assert_eq!(padded, 512);

        // 256 pixels * 4 bytes = 1024 bytes, already aligned
        let width = 256u32;
        let bytes_per_row = width * 4;
        let padded = bytes_per_row.div_ceil(align) * align;
        assert_eq!(padded, 1024);
    }
}
