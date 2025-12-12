//! GPU texture readback utilities.
//!
//! This module provides functionality to read texture data back from the GPU
//! to CPU memory, primarily for testing and screenshot capture.

use std::sync::mpsc;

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
    bytes_per_row: u32,
    padded_bytes_per_row: u32,
}

impl TextureReadback {
    /// Creates a new readback buffer for the given dimensions.
    ///
    /// Assumes RGBA8 format (4 bytes per pixel).
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let bytes_per_pixel = 4u32; // RGBA8
        let bytes_per_row = width * bytes_per_pixel;

        // wgpu requires rows to be aligned to 256 bytes
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = (bytes_per_row + align - 1) / align * align;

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

    /// Maps the staging buffer and returns pixel data as RGBA bytes.
    ///
    /// This is a blocking operation that waits for the GPU to complete.
    /// Call this after submitting the command buffer with `copy_texture_to_buffer`.
    pub fn read_pixels_blocking(&self, device: &wgpu::Device) -> Vec<u8> {
        let buffer_slice = self.staging_buffer.slice(..);

        // Use a channel to wait for the mapping
        let (tx, rx) = mpsc::channel();
        buffer_slice.map_async(wgpu::MapMode::Read, move |result| {
            tx.send(result).unwrap();
        });

        // Poll the device until mapping completes
        let _ = device.poll(wgpu::PollType::wait_indefinitely());

        // Wait for the result
        rx.recv()
            .expect("Channel closed")
            .expect("Buffer mapping failed");

        // Read the data
        let data = buffer_slice.get_mapped_range();

        // Remove row padding if present
        let mut pixels = Vec::with_capacity((self.width * self.height * 4) as usize);
        for row in 0..self.height {
            let start = (row * self.padded_bytes_per_row) as usize;
            let end = start + self.bytes_per_row as usize;
            pixels.extend_from_slice(&data[start..end]);
        }

        drop(data);
        self.staging_buffer.unmap();

        pixels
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
        let padded = (bytes_per_row + align - 1) / align * align;
        assert_eq!(padded, 512);

        // 256 pixels * 4 bytes = 1024 bytes, already aligned
        let width = 256u32;
        let bytes_per_row = width * 4;
        let padded = (bytes_per_row + align - 1) / align * align;
        assert_eq!(padded, 1024);
    }
}
