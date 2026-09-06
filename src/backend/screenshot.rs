//! Window screenshots read straight from the swapchain.
//!
//! A screenshot is requested with `Renderer::request_screenshot`, fulfilled
//! by the next presented frame, and collected with
//! `Renderer::take_screenshot`. Reading the surface texture itself means the
//! capture needs neither the window's position on screen nor any OS
//! screenshot tool — it works identically on Wayland (which never tells a
//! client where its window is), X11, macOS, Windows, and the web canvas.

use std::io::Cursor;

use super::readback::ReadbackError;

/// An RGBA8 copy of one presented frame, in physical pixels, rows top-down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
    /// Straight-alpha RGBA8 pixels, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Why a requested screenshot could not be produced.
#[derive(Debug, thiserror::Error)]
pub enum ScreenshotError {
    /// The surface cannot be read back on this device or format.
    #[error("surface cannot be read back: {0}")]
    Unsupported(String),
    /// Copying the surface texture to CPU memory failed.
    #[error("readback failed: {0}")]
    Readback(#[from] ReadbackError),
    /// Encoding the pixels as PNG failed.
    #[error("PNG encoding failed: {0}")]
    Encode(String),
}

impl Screenshot {
    /// Encodes the screenshot as a PNG file.
    pub fn to_png(&self) -> Result<Vec<u8>, ScreenshotError> {
        // The encoder asserts on a short buffer; check first so a malformed
        // value is an error, never a panic.
        let expected = (self.width as usize) * (self.height as usize) * 4;
        if self.rgba.len() != expected {
            return Err(ScreenshotError::Encode(format!(
                "pixel buffer is {} bytes, expected {expected} for {}x{} RGBA8",
                self.rgba.len(),
                self.width,
                self.height
            )));
        }
        let mut buf = Cursor::new(Vec::new());
        image::write_buffer_with_format(
            &mut buf,
            &self.rgba,
            self.width,
            self.height,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .map_err(|e| ScreenshotError::Encode(e.to_string()))?;
        Ok(buf.into_inner())
    }
}

/// Byte order of a surface texture's 8-bit channels as they come out of readback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChannelOrder {
    /// Bytes are already R, G, B, A.
    Rgba,
    /// Bytes are B, G, R, A — the common swapchain layout on desktop.
    Bgra,
}

/// Classifies a surface format for readback, rejecting anything that is not
/// four 8-bit channels (the only layout [`Screenshot`] represents).
pub(crate) fn channel_order(format: wgpu::TextureFormat) -> Result<ChannelOrder, ScreenshotError> {
    use wgpu::TextureFormat::*;
    match format {
        Rgba8Unorm | Rgba8UnormSrgb => Ok(ChannelOrder::Rgba),
        Bgra8Unorm | Bgra8UnormSrgb => Ok(ChannelOrder::Bgra),
        other => Err(ScreenshotError::Unsupported(format!(
            "surface format {other:?} is not an 8-bit RGBA or BGRA format"
        ))),
    }
}

/// Normalises raw surface bytes to straight RGBA.
///
/// An opaque swapchain's alpha channel is never shown — the display
/// compositor ignores it and drivers leave whatever the clear wrote — so for
/// `opaque` surfaces alpha is forced to 255 rather than trusting it.
pub(crate) fn normalize_pixels(mut pixels: Vec<u8>, order: ChannelOrder, opaque: bool) -> Vec<u8> {
    for px in pixels.as_chunks_mut::<4>().0 {
        if order == ChannelOrder::Bgra {
            px.swap(0, 2);
        }
        if opaque {
            px[3] = 255;
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_order_accepts_only_8bit_four_channel_formats() {
        use wgpu::TextureFormat::*;
        assert_eq!(channel_order(Rgba8UnormSrgb).unwrap(), ChannelOrder::Rgba);
        assert_eq!(channel_order(Rgba8Unorm).unwrap(), ChannelOrder::Rgba);
        assert_eq!(channel_order(Bgra8UnormSrgb).unwrap(), ChannelOrder::Bgra);
        assert_eq!(channel_order(Bgra8Unorm).unwrap(), ChannelOrder::Bgra);
        assert!(matches!(
            channel_order(Rgba16Float),
            Err(ScreenshotError::Unsupported(_))
        ));
        assert!(matches!(
            channel_order(Rgb10a2Unorm),
            Err(ScreenshotError::Unsupported(_))
        ));
    }

    #[test]
    fn normalize_swizzles_bgra_and_forces_opaque_alpha() {
        let bgra = vec![1, 2, 3, 0, 10, 20, 30, 7];
        let rgba = normalize_pixels(bgra, ChannelOrder::Bgra, true);
        assert_eq!(rgba, vec![3, 2, 1, 255, 30, 20, 10, 255]);
    }

    #[test]
    fn normalize_keeps_rgba_and_alpha_for_transparent_surfaces() {
        let rgba = vec![1, 2, 3, 0, 10, 20, 30, 7];
        assert_eq!(
            normalize_pixels(rgba.clone(), ChannelOrder::Rgba, false),
            rgba
        );
    }

    #[test]
    fn png_round_trips_pixels() {
        let shot = Screenshot {
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        };
        let png = shot.to_png().unwrap();
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(decoded.into_raw(), shot.rgba);
    }

    #[test]
    fn png_rejects_mismatched_buffer() {
        let shot = Screenshot {
            width: 3,
            height: 3,
            rgba: vec![0; 4],
        };
        assert!(matches!(shot.to_png(), Err(ScreenshotError::Encode(_))));
    }
}
