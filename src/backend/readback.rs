//! GPU texture readback utilities.
//!
//! This module provides functionality to read texture data back from the GPU
//! to CPU memory, primarily for testing and screenshot capture.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, mpsc};
use std::task::{Context, Poll, Waker};

use super::allocate::{self, OverDeviceLimit};

/// Errors that can occur during texture readback.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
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

    /// A row of the texture is longer than the device's largest buffer.
    #[error(transparent)]
    OverDeviceLimit(#[from] OverDeviceLimit),
}

/// Reads texture contents back to CPU memory.
///
/// This struct manages the staging buffers for texture readback.
/// The workflow is:
/// 1. Create a `TextureReadback` for your texture dimensions
/// 2. Call `copy_texture_to_buffer` to queue the copy
/// 3. Submit the command buffer
/// 4. Call `read_pixels_blocking` to get the data
///
/// The texture's rows are staged in bands, each in a buffer the device
/// holds: a frame of any size the device renders reads back whole, though
/// its bytes exceed the device's largest buffer (a 16384-texel square frame is
/// 1 GiB at four bytes a texel, and lumina asks every device for 256 MiB
/// buffers, [`device_limits`](crate::backend::device_limits)).
pub struct TextureReadback {
    /// The texture's rows, top to bottom.
    bands: Vec<Band>,
    width: u32,
    height: u32,
    bytes_per_row: u32,
    padded_bytes_per_row: u32,
}

/// A staging buffer holding `rows` whole rows of the texture from
/// `first_row` down, each padded to the copy alignment.
struct Band {
    buffer: wgpu::Buffer,
    first_row: u32,
    rows: u32,
}

impl TextureReadback {
    /// Creates a readback buffer for an 8-bit four-channel texture (RGBA8 or
    /// BGRA8, 4 bytes per pixel).
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] as [`with_bytes_per_pixel`](Self::with_bytes_per_pixel)
    /// has it.
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Result<Self, OverDeviceLimit> {
        Self::with_bytes_per_pixel(device, width, height, 4)
    }

    /// Creates a readback buffer for a texture whose texels are
    /// `bytes_per_pixel` wide — 8 for `Rgba16Float`, 4 for the 8-bit and
    /// `Rgb10a2Unorm` formats. The bytes come back exactly as the texture
    /// stores them; decoding is the caller's.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] when one row is longer than the device's largest
    /// buffer, which no texture the device holds has.
    pub fn with_bytes_per_pixel(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        bytes_per_pixel: u32,
    ) -> Result<Self, OverDeviceLimit> {
        Self::in_bands(
            device,
            width,
            height,
            bytes_per_pixel,
            device.limits().max_buffer_size,
        )
    }

    /// Stages the rows in bands of at most `band_bytes` each, or one row
    /// where a row is longer.
    fn in_bands(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        bytes_per_pixel: u32,
        band_bytes: u64,
    ) -> Result<Self, OverDeviceLimit> {
        let label = "Texture Readback Buffer";
        let bytes_per_row = u64::from(width) * u64::from(bytes_per_pixel);
        // wgpu requires rows to be aligned to 256 bytes
        let align = u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let padded_bytes_per_row = bytes_per_row.div_ceil(align) * align;
        // A copy counts a row's bytes in a u32.
        let row_in_u32 = |bytes: u64| {
            u32::try_from(bytes).map_err(|_| OverDeviceLimit {
                label: label.to_owned(),
                limit: allocate::DeviceLimit::BufferSize,
                requested: bytes,
                allowed: u64::from(u32::MAX),
            })
        };
        let bands = band_rows(height, padded_bytes_per_row, band_bytes)
            .map(|(first_row, rows)| {
                let buffer = allocate::buffer(
                    device,
                    &wgpu::BufferDescriptor {
                        label: Some(label),
                        size: padded_bytes_per_row * u64::from(rows),
                        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                        mapped_at_creation: false,
                    },
                )?;
                Ok(Band {
                    buffer,
                    first_row,
                    rows,
                })
            })
            .collect::<Result<_, OverDeviceLimit>>()?;
        Ok(Self {
            bands,
            width,
            height,
            bytes_per_row: row_in_u32(bytes_per_row)?,
            padded_bytes_per_row: row_in_u32(padded_bytes_per_row)?,
        })
    }

    /// Queues a copy from the texture to the staging buffers.
    ///
    /// Call this before submitting the command encoder.
    pub fn copy_texture_to_buffer(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
    ) {
        for band in &self.bands {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: band.first_row,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &band.buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(self.padded_bytes_per_row),
                        rows_per_image: Some(band.rows),
                    },
                },
                wgpu::Extent3d {
                    width: self.width,
                    height: band.rows,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Maps the staging buffers and returns the texture's bytes, row padding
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
        // Use a channel to wait for the mappings
        let (tx, rx) = mpsc::channel();
        for band in &self.bands {
            let tx = tx.clone();
            band.buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    // Ignore send error - receiver might have been dropped if caller gave up
                    let _ = tx.send(result);
                });
        }
        drop(tx);

        // Poll the device until mapping completes
        let _ = device.poll(wgpu::PollType::wait_indefinitely());

        for _ in &self.bands {
            rx.recv().map_err(|_| ReadbackError::ChannelClosed)??;
        }

        self.extract_mapped_pixels()
    }

    /// Maps the staging buffers asynchronously and returns the texture's bytes,
    /// row padding removed, in the texture's own format.
    ///
    /// Intended for targets where blocking on `device.poll` is unavailable
    /// (such as WebGPU on `wasm32`, where the browser resolves `map_async`
    /// promises on the event loop). Call this after submitting the command
    /// encoder containing [`copy_texture_to_buffer`](Self::copy_texture_to_buffer).
    ///
    /// # Errors
    ///
    /// Returns [`ReadbackError::BufferMapFailed`] if GPU buffer mapping fails,
    /// or [`ReadbackError::MappedRange`] if the mapped range cannot be read.
    pub async fn read_pixels_async(self) -> Result<Vec<u8>, ReadbackError> {
        let mut futures = Vec::with_capacity(self.bands.len());
        for band in &self.bands {
            let state = Arc::new(Mutex::new(BufferMapState::default()));
            let cb_state = Arc::clone(&state);
            band.buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    complete_buffer_map(&cb_state, result);
                });
            futures.push(BufferMapFuture { state });
        }

        for fut in futures {
            fut.await?;
        }

        self.extract_mapped_pixels()
    }

    fn extract_mapped_pixels(&self) -> Result<Vec<u8>, ReadbackError> {
        let row = self.bytes_per_row as usize;
        let padded_row = self.padded_bytes_per_row as usize;
        let mut pixels = Vec::with_capacity(row * self.height as usize);
        for band in &self.bands {
            let data = band.buffer.slice(..).get_mapped_range()?;
            for padded in data.chunks_exact(padded_row) {
                if let Some(slice) = padded.get(..row) {
                    pixels.extend_from_slice(slice);
                }
            }
            drop(data);
            band.buffer.unmap();
        }

        Ok(pixels)
    }

    /// Returns the dimensions this readback was created for.
    #[inline]
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

/// The bands, as `(first_row, rows)`, that stage `height` rows of
/// `padded_row` bytes in buffers of at most `band_bytes`: as many whole rows
/// as fit, and never fewer than one.
fn band_rows(height: u32, padded_row: u64, band_bytes: u64) -> impl Iterator<Item = (u32, u32)> {
    let per_band = u32::try_from(band_bytes / padded_row.max(1))
        .unwrap_or(u32::MAX)
        .max(1);
    (0..height)
        .step_by(per_band as usize)
        .map(move |first_row| (first_row, per_band.min(height - first_row)))
}

#[derive(Default)]
struct BufferMapState {
    result: Option<Result<(), wgpu::BufferAsyncError>>,
    waker: Option<Waker>,
}

struct BufferMapFuture {
    state: Arc<Mutex<BufferMapState>>,
}

fn complete_buffer_map(
    state: &Arc<Mutex<BufferMapState>>,
    result: Result<(), wgpu::BufferAsyncError>,
) {
    let waker = {
        let mut guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.result = Some(result);
        guard.waker.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
}

impl Future for BufferMapFuture {
    type Output = Result<(), wgpu::BufferAsyncError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(result) = guard.result.take() {
            Poll::Ready(result)
        } else {
            guard.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: u64 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64;

    #[test]
    fn rows_band_by_whole_rows_within_the_budget() {
        let bands: Vec<_> = band_rows(10, ROW, 4 * ROW + ROW / 2).collect();
        assert_eq!(bands, [(0, 4), (4, 4), (8, 2)]);
        assert_eq!(band_rows(10, ROW, 100 * ROW).collect::<Vec<_>>(), [(0, 10)]);
        assert_eq!(band_rows(0, ROW, ROW).count(), 0);
    }

    /// A row longer than the budget still takes a band of its own, which
    /// the allocation then refuses.
    #[test]
    fn a_row_past_the_budget_bands_alone() {
        assert_eq!(
            band_rows(3, 4 * ROW, ROW).collect::<Vec<_>>(),
            [(0, 1), (1, 1), (2, 1)]
        );
    }

    /// Read back through bands of three rows, a frame matches what one
    /// buffer reads, row padding and all.
    #[test]
    fn a_banded_readback_reads_the_texture_whole() {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for readback tests");
        let (device, queue) = (ctx.device(), ctx.queue());
        // 70 texels a row pads 280 bytes to 512; 11 rows make a partial band.
        let (width, height) = (70, 11);
        let texels: Vec<u8> = (0..width * height * 4)
            .map(|i| (i * 7 % 251) as u8)
            .collect();
        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("readback probe"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
        )
        .expect("probe texture");
        queue.write_texture(
            texture.as_image_copy(),
            &texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            texture.size(),
        );

        let read = |readback: TextureReadback| {
            let mut encoder = device.create_command_encoder(&Default::default());
            readback.copy_texture_to_buffer(&mut encoder, &texture);
            queue.submit([encoder.finish()]);
            readback.read_pixels_blocking(device).expect("pixels")
        };
        let banded = TextureReadback::in_bands(device, width, height, 4, 3 * 512).expect("bands");
        assert_eq!(banded.bands.len(), 4);
        assert_eq!(read(banded), texels);
        let whole = TextureReadback::new(device, width, height).expect("one buffer");
        assert_eq!(whole.bands.len(), 1);
        assert_eq!(read(whole), texels);
    }

    #[test]
    fn buffer_map_future_resolves_both_before_and_after_poll() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::task::Wake;

        struct FlagWaker(AtomicBool);
        impl Wake for FlagWaker {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        // Case 1: callback completes before first poll.
        let state = Arc::new(Mutex::new(BufferMapState::default()));
        complete_buffer_map(&state, Ok(()));
        let mut fut = BufferMapFuture { state };
        let flag = Arc::new(FlagWaker(AtomicBool::new(false)));
        let waker = Waker::from(Arc::clone(&flag));
        let mut cx = Context::from_waker(&waker);
        assert!(matches!(
            Pin::new(&mut fut).poll(&mut cx),
            Poll::Ready(Ok(()))
        ));

        // Case 2: polled while pending, then completed asynchronously.
        let state = Arc::new(Mutex::new(BufferMapState::default()));
        let mut fut = BufferMapFuture {
            state: Arc::clone(&state),
        };
        assert!(matches!(Pin::new(&mut fut).poll(&mut cx), Poll::Pending));
        assert!(!flag.0.load(Ordering::SeqCst));
        complete_buffer_map(&state, Ok(()));
        assert!(flag.0.load(Ordering::SeqCst));
        assert!(matches!(
            Pin::new(&mut fut).poll(&mut cx),
            Poll::Ready(Ok(()))
        ));
    }
}
