//! Clipboard operations.
//!
//! This module provides cross-platform clipboard functionality using
//! the `arboard` crate. It supports both text and image data.
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::{Clipboard, ClipboardImage};
//!
//! // Create a clipboard instance
//! let mut clipboard = Clipboard::new()?;
//!
//! // Copy text
//! clipboard.set_text("Hello, World!")?;
//!
//! // Paste text
//! if let Ok(text) = clipboard.get_text() {
//!     println!("Clipboard contains: {}", text);
//! }
//!
//! // Copy an image (RGBA format)
//! let image = ClipboardImage {
//!     width: 100,
//!     height: 100,
//!     rgba: vec![255u8; 100 * 100 * 4],
//! };
//! clipboard.set_image(&image)?;
//! ```
//!
//! # Platform Behavior
//!
//! - **Windows**: Uses the Windows clipboard API
//! - **macOS**: Uses NSPasteboard
//! - **Linux**: Uses X11 selections or Wayland clipboard

use std::path::PathBuf;

use arboard::Clipboard as ArboardClipboard;

pub use crate::api::RichClipboardPayload;

/// Error type for clipboard operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ClipboardError {
    /// Failed to access the clipboard.
    #[error("Clipboard access failed: {0}")]
    Access(String),
    /// Clipboard is empty or contains unsupported data.
    #[error("Clipboard is empty or contains unsupported data")]
    Empty,
    /// Image format or conversion error.
    #[error("Image format error: {0}")]
    Image(String),
    /// The requested content type is not available.
    #[error("Content type not available: {0}")]
    ContentType(String),
    /// Invalid image data size.
    #[error(
        "Invalid image data: expected {expected} bytes for {width}x{height} RGBA, got {actual}"
    )]
    InvalidImageSize {
        /// Expected byte count
        expected: usize,
        /// Actual byte count
        actual: usize,
        /// Image width
        width: u32,
        /// Image height
        height: u32,
    },
}

/// Image data for clipboard operations.
///
/// Images are represented as raw RGBA bytes (4 bytes per pixel).
///
/// # Example
///
/// ```rust
/// use lumina::ClipboardImage;
///
/// // Create a 10x10 red image
/// let mut rgba = Vec::with_capacity(10 * 10 * 4);
/// for _ in 0..(10 * 10) {
///     rgba.extend_from_slice(&[255, 0, 0, 255]); // RGBA red
/// }
///
/// let image = ClipboardImage::new(10, 10, rgba).expect("valid image");
/// assert_eq!(image.width, 10);
/// assert_eq!(image.height, 10);
///
/// // Or use the solid() convenience constructor
/// let blue_image = ClipboardImage::solid(10, 10, 0, 0, 255, 255);
/// ```
#[derive(Debug, Clone)]
pub struct ClipboardImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// RGBA pixel data (4 bytes per pixel).
    pub rgba: Vec<u8>,
}

impl ClipboardImage {
    /// Create a new clipboard image.
    ///
    /// # Errors
    ///
    /// Returns `ClipboardError::InvalidImageSize` if `rgba.len() != width * height * 4`.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, ClipboardError> {
        let expected = (width * height * 4) as usize;
        if rgba.len() != expected {
            return Err(ClipboardError::InvalidImageSize {
                expected,
                actual: rgba.len(),
                width,
                height,
            });
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Create a new clipboard image without validation.
    ///
    /// # Safety
    ///
    /// The caller must ensure that `rgba.len() == width * height * 4`.
    /// Using incorrect sizes will lead to out-of-bounds access in pixel operations.
    pub fn new_unchecked(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        debug_assert_eq!(
            rgba.len(),
            (width * height * 4) as usize,
            "RGBA data size mismatch"
        );
        Self {
            width,
            height,
            rgba,
        }
    }

    /// Create a solid color image.
    ///
    /// # Arguments
    ///
    /// * `width` - Width in pixels
    /// * `height` - Height in pixels
    /// * `r`, `g`, `b`, `a` - Color components (0-255)
    pub fn solid(width: u32, height: u32, r: u8, g: u8, b: u8, a: u8) -> Self {
        let pixel_count = (width * height) as usize;
        let mut rgba = Vec::with_capacity(pixel_count * 4);
        for _ in 0..pixel_count {
            rgba.extend_from_slice(&[r, g, b, a]);
        }
        Self {
            width,
            height,
            rgba,
        }
    }

    /// Get the number of pixels.
    pub fn pixel_count(&self) -> usize {
        (self.width * self.height) as usize
    }

    /// Get a pixel at the given coordinates.
    ///
    /// Returns `None` if coordinates are out of bounds.
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y * self.width + x) * 4) as usize;
        Some([
            self.rgba[idx],
            self.rgba[idx + 1],
            self.rgba[idx + 2],
            self.rgba[idx + 3],
        ])
    }

    /// Set a pixel at the given coordinates.
    ///
    /// Does nothing if coordinates are out of bounds.
    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x < self.width && y < self.height {
            let idx = ((y * self.width + x) * 4) as usize;
            self.rgba[idx] = rgba[0];
            self.rgba[idx + 1] = rgba[1];
            self.rgba[idx + 2] = rgba[2];
            self.rgba[idx + 3] = rgba[3];
        }
    }
}

/// Clipboard manager.
///
/// Provides access to the system clipboard for reading and writing
/// text and image data.
///
/// # Example
///
/// ```rust,ignore
/// use lumina::Clipboard;
///
/// let mut clipboard = Clipboard::new()?;
///
/// // Check what's on the clipboard
/// if let Ok(text) = clipboard.get_text() {
///     println!("Text: {}", text);
/// } else if let Ok(image) = clipboard.get_image() {
///     println!("Image: {}x{}", image.width, image.height);
/// }
/// ```
pub struct Clipboard {
    inner: ArboardClipboard,
}

impl Clipboard {
    /// Create a new clipboard instance.
    ///
    /// # Errors
    ///
    /// Returns an error if the clipboard cannot be accessed.
    pub fn new() -> Result<Self, ClipboardError> {
        let inner = ArboardClipboard::new().map_err(|e| ClipboardError::Access(e.to_string()))?;
        Ok(Self { inner })
    }

    /// Get text from the clipboard.
    ///
    /// # Errors
    ///
    /// Returns `ClipboardError::Empty` if no text is available.
    pub fn get_text(&mut self) -> Result<String, ClipboardError> {
        self.inner.get_text().map_err(|e| match e {
            arboard::Error::ContentNotAvailable => ClipboardError::Empty,
            _ => ClipboardError::Access(e.to_string()),
        })
    }

    /// Set text to the clipboard.
    ///
    /// # Errors
    ///
    /// Returns an error if the text cannot be written.
    pub fn set_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.inner
            .set_text(text)
            .map_err(|e| ClipboardError::Access(e.to_string()))
    }

    /// Set text to the clipboard (owned version).
    ///
    /// This is more efficient when you already have an owned String.
    pub fn set_text_owned(&mut self, text: String) -> Result<(), ClipboardError> {
        self.inner
            .set_text(text)
            .map_err(|e| ClipboardError::Access(e.to_string()))
    }

    /// Get an image from the clipboard.
    ///
    /// # Errors
    ///
    /// Returns `ClipboardError::Empty` if no image is available.
    pub fn get_image(&mut self) -> Result<ClipboardImage, ClipboardError> {
        let image = self.inner.get_image().map_err(|e| match e {
            arboard::Error::ContentNotAvailable => ClipboardError::Empty,
            _ => ClipboardError::Access(e.to_string()),
        })?;

        Ok(ClipboardImage {
            width: image.width as u32,
            height: image.height as u32,
            rgba: image.bytes.into_owned(),
        })
    }

    /// Set an image to the clipboard.
    ///
    /// # Errors
    ///
    /// Returns an error if the image cannot be written.
    pub fn set_image(&mut self, image: &ClipboardImage) -> Result<(), ClipboardError> {
        let img_data = arboard::ImageData {
            width: image.width as usize,
            height: image.height as usize,
            bytes: std::borrow::Cow::Borrowed(&image.rgba),
        };

        self.inner
            .set_image(img_data)
            .map_err(|e| ClipboardError::Image(e.to_string()))
    }

    /// Clear the clipboard.
    ///
    /// # Errors
    ///
    /// Returns an error if the clipboard cannot be cleared.
    pub fn clear(&mut self) -> Result<(), ClipboardError> {
        self.inner
            .clear()
            .map_err(|e| ClipboardError::Access(e.to_string()))
    }

    /// Check if the clipboard contains text.
    ///
    /// Note: This attempts to read the text, which may be slow.
    pub fn has_text(&mut self) -> bool {
        self.get_text().is_ok()
    }

    /// Check if the clipboard contains an image.
    ///
    /// Note: This attempts to read the image, which may be slow.
    pub fn has_image(&mut self) -> bool {
        self.get_image().is_ok()
    }

    /// Get HTML content from the clipboard.
    ///
    /// This is useful for pasting rich text from other applications.
    /// Returns HTML markup if available.
    ///
    /// # Errors
    ///
    /// Returns `ClipboardError::Empty` if no HTML is available.
    /// Returns `ClipboardError::ContentType` if HTML format is not supported.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// if let Ok(html) = clipboard.get_html() {
    ///     println!("Rich content: {}", html);
    /// } else if let Ok(text) = clipboard.get_text() {
    ///     println!("Plain text: {}", text);
    /// }
    /// ```
    pub fn get_html(&mut self) -> Result<String, ClipboardError> {
        #[cfg(target_os = "macos")]
        {
            lumina_macos_shell::read_html().ok_or(ClipboardError::Empty)
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.inner.get().html().map_err(|e| match e {
                arboard::Error::ContentNotAvailable => ClipboardError::Empty,
                arboard::Error::Unknown { description }
                    if description.contains("not supported") =>
                {
                    ClipboardError::ContentType("HTML".to_string())
                }
                _ => ClipboardError::Access(e.to_string()),
            })
        }
    }

    /// Set HTML content to the clipboard with an optional plain text fallback.
    ///
    /// Writes HTML (and plain text when `alt_text` is `Some`) atomically so
    /// rich editors receive HTML while plain-text targets receive the fallback.
    ///
    /// # Errors
    ///
    /// Returns an error if the content cannot be written.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// clipboard.set_html(
    ///     "<b>Hello</b> <i>World</i>",
    ///     Some("Hello World"),
    /// )?;
    /// ```
    pub fn set_html(&mut self, html: &str, alt_text: Option<&str>) -> Result<(), ClipboardError> {
        #[cfg(target_os = "macos")]
        {
            let payload = RichClipboardPayload::build(|p| {
                p.html = Some(html.to_string());
                p.plain_text = alt_text.map(str::to_string);
            });
            self.set_rich(&payload)
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.inner
                .set()
                .html(html, alt_text)
                .map_err(|e| ClipboardError::Access(e.to_string()))
        }
    }

    /// Check if the clipboard contains HTML content.
    ///
    /// Note: This attempts to read the HTML, which may be slow.
    pub fn has_html(&mut self) -> bool {
        self.get_html().is_ok()
    }

    /// Get RTF content from the clipboard.
    ///
    /// Supported natively on macOS (`NSPasteboardTypeRTF`). Returns
    /// [`ClipboardError::ContentType`] on platforms without native RTF support.
    pub fn get_rtf(&mut self) -> Result<String, ClipboardError> {
        #[cfg(target_os = "macos")]
        {
            lumina_macos_shell::read_rtf().ok_or(ClipboardError::Empty)
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(ClipboardError::ContentType("RTF".to_string()))
        }
    }

    /// Set RTF content to the clipboard with an optional plain text fallback.
    ///
    /// Supported natively on macOS (`NSPasteboardTypeRTF` + optional
    /// `NSPasteboardTypeString`). Returns [`ClipboardError::ContentType`] on
    /// platforms without native RTF support.
    pub fn set_rtf(&mut self, rtf: &str, alt_text: Option<&str>) -> Result<(), ClipboardError> {
        #[cfg(target_os = "macos")]
        {
            let payload = RichClipboardPayload::build(|p| {
                p.rtf = Some(rtf.to_string());
                p.plain_text = alt_text.map(str::to_string);
            });
            self.set_rich(&payload)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (rtf, alt_text);
            Err(ClipboardError::ContentType("RTF".to_string()))
        }
    }

    /// Get local file paths from the clipboard.
    ///
    /// On macOS reads `NSPasteboardTypeFileURL` entries via
    /// `lumina-macos-shell`; on Linux and Windows delegates to `arboard`.
    pub fn get_file_paths(&mut self) -> Result<Vec<PathBuf>, ClipboardError> {
        #[cfg(target_os = "macos")]
        {
            let paths = lumina_macos_shell::read_file_paths();
            if paths.is_empty() {
                Err(ClipboardError::Empty)
            } else {
                Ok(paths)
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let paths = self.inner.get().file_list().map_err(|e| match e {
                arboard::Error::ContentNotAvailable => ClipboardError::Empty,
                arboard::Error::Unknown { description }
                    if description.contains("not supported") =>
                {
                    ClipboardError::ContentType("file list".to_string())
                }
                _ => ClipboardError::Access(e.to_string()),
            })?;
            if paths.is_empty() {
                Err(ClipboardError::Empty)
            } else {
                Ok(paths)
            }
        }
    }

    /// Set local file paths on the clipboard.
    ///
    /// On macOS writes `NSURL::fileURLWithPath` objects via
    /// `lumina-macos-shell` so Finder and file-aware apps can paste them; on
    /// Linux and Windows delegates to `arboard`.
    pub fn set_file_paths(&mut self, paths: &[PathBuf]) -> Result<(), ClipboardError> {
        if paths.is_empty() {
            return Err(ClipboardError::Empty);
        }
        #[cfg(target_os = "macos")]
        {
            let payload = RichClipboardPayload::build(|p| {
                p.file_paths = paths.to_vec();
            });
            self.set_rich(&payload)
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.inner
                .set()
                .file_list(paths)
                .map_err(|e| ClipboardError::Access(e.to_string()))
        }
    }

    /// Reads all supported rich representations from the clipboard into a
    /// [`RichClipboardPayload`].
    ///
    /// Returns [`ClipboardError::Empty`] if none of the supported
    /// representations are currently present on the clipboard.
    pub fn get_rich(&mut self) -> Result<RichClipboardPayload, ClipboardError> {
        #[cfg(target_os = "macos")]
        {
            let raw = lumina_macos_shell::read_rich();
            let payload = RichClipboardPayload::build(|p| {
                p.plain_text = raw.plain_text;
                p.html = raw.html;
                p.rtf = raw.rtf;
                p.png = raw.png;
                p.file_paths = raw.file_paths;
            });
            if payload.is_empty() {
                Err(ClipboardError::Empty)
            } else {
                Ok(payload)
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let payload = RichClipboardPayload::build(|p| {
                p.plain_text = self.get_text().ok();
                p.html = self.get_html().ok();
                p.file_paths = self.get_file_paths().unwrap_or_default();
            });
            if payload.is_empty() {
                Err(ClipboardError::Empty)
            } else {
                Ok(payload)
            }
        }
    }

    /// Atomically writes all populated representations of `payload` to the
    /// clipboard.
    ///
    /// On macOS publishes plain text, HTML, RTF, PNG, and file URLs together on
    /// `NSPasteboard`. On Linux and Windows writes file paths when present,
    /// otherwise HTML + optional plain text, otherwise plain text.
    pub fn set_rich(&mut self, payload: &RichClipboardPayload) -> Result<(), ClipboardError> {
        if payload.is_empty() {
            return Err(ClipboardError::Empty);
        }
        #[cfg(target_os = "macos")]
        {
            let shell_payload = lumina_macos_shell::RichClipboardPayload::build(|p| {
                p.plain_text = payload.plain_text.clone();
                p.html = payload.html.clone();
                p.rtf = payload.rtf.clone();
                p.png = payload.png.clone();
                p.file_paths = payload.file_paths.clone();
            });
            if lumina_macos_shell::write_rich(&shell_payload) {
                Ok(())
            } else {
                Err(ClipboardError::Access(
                    "macOS NSPasteboard rejected rich clipboard write".to_string(),
                ))
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            if !payload.file_paths.is_empty() {
                self.set_file_paths(&payload.file_paths)
            } else if let Some(ref html) = payload.html {
                self.set_html(html, payload.plain_text.as_deref())
            } else if let Some(ref text) = payload.plain_text {
                self.set_text(text)
            } else if payload.rtf.is_some() {
                Err(ClipboardError::ContentType("RTF".to_string()))
            } else {
                Err(ClipboardError::ContentType("PNG".to_string()))
            }
        }
    }
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clipboard").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ClipboardImage tests

    #[test]
    fn test_clipboard_image_new() {
        let rgba = vec![255u8; 4 * 4 * 4]; // 4x4 image
        let image = ClipboardImage::new(4, 4, rgba).unwrap();
        assert_eq!(image.width, 4);
        assert_eq!(image.height, 4);
        assert_eq!(image.rgba.len(), 64);
    }

    #[test]
    fn test_clipboard_image_new_invalid_size() {
        let rgba = vec![255u8; 10]; // Wrong size
        let result = ClipboardImage::new(4, 4, rgba);
        assert!(result.is_err());

        if let Err(ClipboardError::InvalidImageSize {
            expected,
            actual,
            width,
            height,
        }) = result
        {
            assert_eq!(expected, 64);
            assert_eq!(actual, 10);
            assert_eq!(width, 4);
            assert_eq!(height, 4);
        } else {
            panic!("Expected InvalidImageSize error");
        }
    }

    #[test]
    fn test_clipboard_image_new_invalid_size_error_message() {
        let rgba = vec![255u8; 10];
        let err = ClipboardImage::new(4, 4, rgba).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("64"));
        assert!(msg.contains("10"));
        assert!(msg.contains("4x4"));
    }

    #[test]
    fn test_clipboard_image_solid() {
        let image = ClipboardImage::solid(2, 2, 255, 0, 0, 255);
        assert_eq!(image.width, 2);
        assert_eq!(image.height, 2);
        assert_eq!(image.rgba.len(), 16);

        // Check all pixels are red
        for i in 0..4 {
            assert_eq!(image.rgba[i * 4], 255); // R
            assert_eq!(image.rgba[i * 4 + 1], 0); // G
            assert_eq!(image.rgba[i * 4 + 2], 0); // B
            assert_eq!(image.rgba[i * 4 + 3], 255); // A
        }
    }

    #[test]
    fn test_clipboard_image_pixel_count() {
        let image = ClipboardImage::solid(10, 20, 0, 0, 0, 255);
        assert_eq!(image.pixel_count(), 200);
    }

    #[test]
    fn test_clipboard_image_get_pixel() {
        let image = ClipboardImage::solid(2, 2, 100, 150, 200, 255);

        let pixel = image.get_pixel(0, 0);
        assert_eq!(pixel, Some([100, 150, 200, 255]));

        let pixel = image.get_pixel(1, 1);
        assert_eq!(pixel, Some([100, 150, 200, 255]));

        // Out of bounds
        assert!(image.get_pixel(2, 0).is_none());
        assert!(image.get_pixel(0, 2).is_none());
    }

    #[test]
    fn test_clipboard_image_set_pixel() {
        let mut image = ClipboardImage::solid(2, 2, 0, 0, 0, 255);

        image.set_pixel(1, 0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 0), Some([255, 0, 0, 255]));
        assert_eq!(image.get_pixel(0, 0), Some([0, 0, 0, 255]));

        // Out of bounds should be ignored
        image.set_pixel(10, 10, [255, 255, 255, 255]);
        // No panic
    }

    #[test]
    fn test_clipboard_image_debug() {
        let image = ClipboardImage::solid(1, 1, 0, 0, 0, 255);
        let debug_str = format!("{:?}", image);
        assert!(debug_str.contains("ClipboardImage"));
        assert!(debug_str.contains("width"));
        assert!(debug_str.contains("height"));
    }

    #[test]
    fn test_clipboard_image_clone() {
        let image = ClipboardImage::solid(2, 2, 128, 128, 128, 255);
        let cloned = image.clone();
        assert_eq!(cloned.width, image.width);
        assert_eq!(cloned.height, image.height);
        assert_eq!(cloned.rgba, image.rgba);
    }

    // ClipboardError tests

    #[test]
    fn test_clipboard_error_access() {
        let err = ClipboardError::Access("test".to_string());
        assert!(err.to_string().contains("Clipboard access failed"));
        assert!(err.to_string().contains("test"));
    }

    #[test]
    fn test_clipboard_error_empty() {
        let err = ClipboardError::Empty;
        assert!(err.to_string().contains("empty"));
    }

    #[test]
    fn test_clipboard_error_image() {
        let err = ClipboardError::Image("bad format".to_string());
        assert!(err.to_string().contains("Image format error"));
    }

    #[test]
    fn test_clipboard_error_content_type() {
        let err = ClipboardError::ContentType("HTML".to_string());
        assert!(err.to_string().contains("Content type not available"));
    }

    #[test]
    fn test_clipboard_error_debug() {
        let err = ClipboardError::Empty;
        let debug_str = format!("{:?}", err);
        assert!(debug_str.contains("Empty"));
    }

    // Note: Clipboard integration tests require a running display server
    // and are marked as ignored. Run with `cargo test -- --ignored` to test.

    #[test]
    #[ignore = "requires display server"]
    fn test_clipboard_text_roundtrip() {
        let mut clipboard = Clipboard::new().unwrap();
        clipboard.set_text("Hello, Lumina!").unwrap();
        let text = clipboard.get_text().unwrap();
        assert_eq!(text, "Hello, Lumina!");
    }

    #[test]
    #[ignore = "requires display server"]
    fn test_clipboard_image_roundtrip() {
        let mut clipboard = Clipboard::new().unwrap();
        let original = ClipboardImage::solid(10, 10, 255, 0, 128, 255);
        clipboard.set_image(&original).unwrap();

        let retrieved = clipboard.get_image().unwrap();
        assert_eq!(retrieved.width, original.width);
        assert_eq!(retrieved.height, original.height);
        // Note: Some systems may modify alpha, so we don't check exact equality
    }

    #[test]
    #[ignore = "requires display server"]
    fn test_clipboard_clear() {
        let mut clipboard = Clipboard::new().unwrap();
        clipboard.set_text("Some text").unwrap();
        clipboard.clear().unwrap();
        // After clear, text should not be available
        assert!(clipboard.get_text().is_err());
    }
}
