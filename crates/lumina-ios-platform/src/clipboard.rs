//! Native iOS system clipboard backed by `UIPasteboard::generalPasteboard()`.
//!
//! All pasteboard operations serialize onto the iOS main thread. On non-iOS
//! targets every function is a safe no-op returning `None` or `false`.

/// Reads plain text from `UIPasteboard.generalPasteboard`.
pub fn get_clipboard_text() -> Option<String> {
    #[cfg(target_os = "ios")]
    {
        ios::get_text()
    }
    #[cfg(not(target_os = "ios"))]
    {
        None
    }
}

/// Writes plain text to `UIPasteboard.generalPasteboard`.
pub fn set_clipboard_text(text: &str) -> bool {
    #[cfg(target_os = "ios")]
    {
        ios::set_text(text)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = text;
        false
    }
}

/// Reads a URL string from `UIPasteboard.generalPasteboard`.
pub fn get_clipboard_url() -> Option<String> {
    #[cfg(target_os = "ios")]
    {
        ios::get_url()
    }
    #[cfg(not(target_os = "ios"))]
    {
        None
    }
}

/// Writes a URL string to `UIPasteboard.generalPasteboard`.
///
/// Returns `false` if `url` cannot be parsed as an `NSURL` or on non-iOS targets.
pub fn set_clipboard_url(url: &str) -> bool {
    #[cfg(target_os = "ios")]
    {
        ios::set_url(url)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = url;
        false
    }
}

/// Reads the current pasteboard image encoded as PNG bytes.
pub fn get_clipboard_image_png() -> Option<Vec<u8>> {
    #[cfg(target_os = "ios")]
    {
        ios::get_image_png()
    }
    #[cfg(not(target_os = "ios"))]
    {
        None
    }
}

/// Decodes `png` into a `UIImage` and writes it to `UIPasteboard.generalPasteboard`.
///
/// Returns `false` if `png` is empty, fails `UIImage` decoding, or on non-iOS targets.
pub fn set_clipboard_image_png(png: &[u8]) -> bool {
    #[cfg(target_os = "ios")]
    {
        ios::set_image_png(png)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = png;
        false
    }
}

/// Clears all items from `UIPasteboard.generalPasteboard`.
pub fn clear_clipboard() -> bool {
    #[cfg(target_os = "ios")]
    {
        ios::clear()
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSString, NSURL};
    use objc2_ui_kit::{UIImage, UIPasteboard};

    use crate::ios_util::run_on_main;

    pub(super) fn get_text() -> Option<String> {
        run_on_main(|_mtm| {
            let pb = UIPasteboard::generalPasteboard();
            // SAFETY: Non-atomic UIPasteboard property accessed exclusively on the main thread.
            #[allow(unsafe_code)]
            let value = unsafe { pb.string() };
            value.map(|s| s.to_string())
        })
    }

    pub(super) fn set_text(text: &str) -> bool {
        let owned = text.to_owned();
        run_on_main(move |_mtm| {
            let pb = UIPasteboard::generalPasteboard();
            let ns = NSString::from_str(&owned);
            // SAFETY: Non-atomic UIPasteboard setter accessed exclusively on the main thread.
            #[allow(unsafe_code)]
            unsafe {
                pb.setString(Some(&ns));
            }
            true
        })
    }

    pub(super) fn get_url() -> Option<String> {
        run_on_main(|_mtm| {
            let pb = UIPasteboard::generalPasteboard();
            // SAFETY: Non-atomic UIPasteboard property accessed exclusively on the main thread.
            #[allow(unsafe_code)]
            let url = unsafe { pb.URL() };
            url.and_then(|u| u.absoluteString()).map(|s| s.to_string())
        })
    }

    pub(super) fn set_url(url: &str) -> bool {
        let owned = url.to_owned();
        run_on_main(move |_mtm| {
            let ns = NSString::from_str(&owned);
            let Some(ns_url) = NSURL::URLWithString(&ns) else {
                return false;
            };
            let pb = UIPasteboard::generalPasteboard();
            // SAFETY: Non-atomic UIPasteboard setter accessed exclusively on the main thread.
            #[allow(unsafe_code)]
            unsafe {
                pb.setURL(Some(&ns_url));
            }
            true
        })
    }

    pub(super) fn get_image_png() -> Option<Vec<u8>> {
        run_on_main(|_mtm| {
            let pb = UIPasteboard::generalPasteboard();
            // SAFETY: Non-atomic UIPasteboard property accessed exclusively on the main thread.
            #[allow(unsafe_code)]
            let image = unsafe { pb.image() }?;
            let data = image.png_representation()?;
            Some(data.to_vec())
        })
    }

    pub(super) fn set_image_png(png: &[u8]) -> bool {
        if png.is_empty() {
            return false;
        }
        let bytes = png.to_vec();
        run_on_main(move |_mtm| {
            let data = NSData::with_bytes(&bytes);
            let Some(image) = UIImage::imageWithData(&data) else {
                return false;
            };
            let pb = UIPasteboard::generalPasteboard();
            // SAFETY: Non-atomic UIPasteboard setter accessed exclusively on the main thread.
            #[allow(unsafe_code)]
            unsafe {
                pb.setImage(Some(&image));
            }
            true
        })
    }

    pub(super) fn clear() -> bool {
        run_on_main(|_mtm| {
            let pb = UIPasteboard::generalPasteboard();
            let empty: Retained<NSArray<NSDictionary<NSString, AnyObject>>> = NSArray::new();
            // SAFETY: Empty array of pasteboard item dictionaries, set on the main thread.
            #[allow(unsafe_code)]
            unsafe {
                pb.setItems(&empty);
            }
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn non_ios_clipboard_operations_are_safe_noops() {
        assert_eq!(get_clipboard_text(), None);
        assert!(!set_clipboard_text("hello"));
        assert_eq!(get_clipboard_url(), None);
        assert!(!set_clipboard_url("https://lumina-rs.org"));
        assert_eq!(get_clipboard_image_png(), None);
        assert!(!set_clipboard_image_png(&[0x89, b'P', b'N', b'G']));
        assert!(!clear_clipboard());
    }
}
