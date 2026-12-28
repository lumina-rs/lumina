//! Rich `NSPasteboard` UTI exchange for macOS.
//!
//! Reads and writes multi-representation pasteboard payloads (`public.utf8-plain-text`,
//! `public.html`, `public.rtf`, `public.png`, and `public.file-url`) atomically on
//! `NSPasteboard::generalPasteboard()`. On non-macOS targets all functions are safe
//! no-ops.

use std::path::PathBuf;

/// Multi-representation clipboard payload exchanged with macOS `NSPasteboard`.
///
/// Any combination of representations may be populated simultaneously; writing
/// a [`RichClipboardPayload`] clears the pasteboard once and publishes every
/// populated representation atomically so rich editors receive HTML/RTF,
/// terminals receive plain text, and Finder receives file URLs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RichClipboardPayload {
    /// Plain UTF-8 text (`NSPasteboardTypeString`).
    pub plain_text: Option<String>,
    /// HTML markup (`NSPasteboardTypeHTML`).
    pub html: Option<String>,
    /// Rich Text Format document (`NSPasteboardTypeRTF`).
    pub rtf: Option<String>,
    /// PNG-encoded image bytes (`NSPasteboardTypePNG`).
    pub png: Option<Vec<u8>>,
    /// Local filesystem paths (`NSPasteboardTypeFileURL` / `NSURL`).
    pub file_paths: Vec<PathBuf>,
}

impl RichClipboardPayload {
    /// Builds a [`RichClipboardPayload`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut payload = Self::default();
        f(&mut payload);
        payload
    }

    /// Returns a modified copy of `self` after running `f`.
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Returns `true` when none of the payload representations are populated.
    pub fn is_empty(&self) -> bool {
        self.plain_text.is_none()
            && self.html.is_none()
            && self.rtf.is_none()
            && self.png.is_none()
            && self.file_paths.is_empty()
    }
}

/// Reads HTML markup (`NSPasteboardTypeHTML`) from the general macOS pasteboard.
///
/// Returns `None` on non-macOS targets or when no HTML representation is present.
pub fn read_html() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
        macos_pasteboard::read_html_from(&pb)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Reads RTF markup (`NSPasteboardTypeRTF`) from the general macOS pasteboard.
///
/// Returns `None` on non-macOS targets or when no RTF representation is present.
pub fn read_rtf() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
        macos_pasteboard::read_rtf_from(&pb)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Reads local file paths (`NSPasteboardTypeFileURL`) from the general macOS pasteboard.
///
/// Returns an empty `Vec` on non-macOS targets or when no file URLs are present.
pub fn read_file_paths() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
        macos_pasteboard::read_file_paths_from(&pb)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// Reads PNG-encoded image bytes (`NSPasteboardTypePNG`) from the general macOS pasteboard.
///
/// Returns `None` on non-macOS targets or when no PNG representation is present.
pub fn read_png() -> Option<Vec<u8>> {
    #[cfg(target_os = "macos")]
    {
        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
        macos_pasteboard::read_png_from(&pb)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Reads all supported representations from the general macOS pasteboard into a
/// [`RichClipboardPayload`].
///
/// Returns [`RichClipboardPayload::default`] on non-macOS targets.
pub fn read_rich() -> RichClipboardPayload {
    #[cfg(target_os = "macos")]
    {
        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
        macos_pasteboard::read_rich_from(&pb)
    }
    #[cfg(not(target_os = "macos"))]
    {
        RichClipboardPayload::default()
    }
}

/// Atomically replaces the general macOS pasteboard contents with every
/// populated representation in `payload`.
///
/// Calls `clearContents()` first, then writes plain text, HTML, RTF, PNG, and
/// file URLs together. Returns `false` if `payload` is empty, on non-macOS
/// targets, or if AppKit rejects the write.
pub fn write_rich(payload: &RichClipboardPayload) -> bool {
    #[cfg(target_os = "macos")]
    {
        let pb = objc2_app_kit::NSPasteboard::generalPasteboard();
        macos_pasteboard::write_rich_to(&pb, payload)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = payload;
        false
    }
}

#[cfg(target_os = "macos")]
mod macos_pasteboard {
    use std::path::PathBuf;

    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{
        NSPasteboard, NSPasteboardItem, NSPasteboardType, NSPasteboardTypeFileURL,
        NSPasteboardTypeHTML, NSPasteboardTypePNG, NSPasteboardTypeRTF, NSPasteboardTypeString,
        NSPasteboardWriting,
    };
    use objc2_foundation::{NSArray, NSData, NSString, NSURL};

    use super::RichClipboardPayload;

    fn pb_type_string() -> &'static NSPasteboardType {
        // SAFETY: Immutable AppKit extern static constant initialized by the dynamic linker.
        #[allow(unsafe_code)]
        unsafe {
            NSPasteboardTypeString
        }
    }

    fn pb_type_html() -> &'static NSPasteboardType {
        // SAFETY: Immutable AppKit extern static constant initialized by the dynamic linker.
        #[allow(unsafe_code)]
        unsafe {
            NSPasteboardTypeHTML
        }
    }

    fn pb_type_rtf() -> &'static NSPasteboardType {
        // SAFETY: Immutable AppKit extern static constant initialized by the dynamic linker.
        #[allow(unsafe_code)]
        unsafe {
            NSPasteboardTypeRTF
        }
    }

    fn pb_type_png() -> &'static NSPasteboardType {
        // SAFETY: Immutable AppKit extern static constant initialized by the dynamic linker.
        #[allow(unsafe_code)]
        unsafe {
            NSPasteboardTypePNG
        }
    }

    fn pb_type_file_url() -> &'static NSPasteboardType {
        // SAFETY: Immutable AppKit extern static constant initialized by the dynamic linker.
        #[allow(unsafe_code)]
        unsafe {
            NSPasteboardTypeFileURL
        }
    }

    pub(super) fn read_string_from(pb: &NSPasteboard) -> Option<String> {
        pb.stringForType(pb_type_string()).map(|s| s.to_string())
    }

    pub(super) fn read_html_from(pb: &NSPasteboard) -> Option<String> {
        if let Some(s) = pb.stringForType(pb_type_html()) {
            return Some(s.to_string());
        }
        pb.dataForType(pb_type_html())
            .and_then(|d| String::from_utf8(d.to_vec()).ok())
    }

    pub(super) fn read_rtf_from(pb: &NSPasteboard) -> Option<String> {
        if let Some(s) = pb.stringForType(pb_type_rtf()) {
            return Some(s.to_string());
        }
        pb.dataForType(pb_type_rtf())
            .and_then(|d| String::from_utf8(d.to_vec()).ok())
    }

    pub(super) fn read_png_from(pb: &NSPasteboard) -> Option<Vec<u8>> {
        pb.dataForType(pb_type_png()).map(|d| d.to_vec())
    }

    pub(super) fn read_file_paths_from(pb: &NSPasteboard) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let Some(items) = pb.pasteboardItems() else {
            return paths;
        };
        let file_url_type = pb_type_file_url();
        for item in items.iter() {
            let Some(url_str) = item.stringForType(file_url_type) else {
                continue;
            };
            let Some(url) = NSURL::URLWithString(&url_str) else {
                continue;
            };
            if !url.isFileURL() {
                continue;
            }
            // Resolve `file:///.file/id=...` file reference URLs when present.
            let resolved = url.filePathURL().unwrap_or(url);
            if let Some(path) = resolved.path() {
                let s = path.to_string();
                if !s.is_empty() {
                    paths.push(PathBuf::from(s));
                }
            }
        }
        paths
    }

    pub(super) fn read_rich_from(pb: &NSPasteboard) -> RichClipboardPayload {
        RichClipboardPayload {
            plain_text: read_string_from(pb),
            html: read_html_from(pb),
            rtf: read_rtf_from(pb),
            png: read_png_from(pb),
            file_paths: read_file_paths_from(pb),
        }
    }

    pub(super) fn write_rich_to(pb: &NSPasteboard, payload: &RichClipboardPayload) -> bool {
        if payload.is_empty() {
            return false;
        }

        let has_inline_reps = payload.plain_text.is_some()
            || payload.html.is_some()
            || payload.rtf.is_some()
            || payload.png.is_some();

        let mut writers: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = Vec::new();

        if has_inline_reps {
            let item = NSPasteboardItem::new();
            let mut set_any = false;
            if let Some(ref text) = payload.plain_text {
                let ns = NSString::from_str(text);
                set_any |= item.setString_forType(&ns, pb_type_string());
            }
            if let Some(ref html) = payload.html {
                let ns = NSString::from_str(html);
                set_any |= item.setString_forType(&ns, pb_type_html());
            }
            if let Some(ref rtf) = payload.rtf {
                let data = NSData::with_bytes(rtf.as_bytes());
                set_any |= item.setData_forType(&data, pb_type_rtf());
            }
            if let Some(ref png) = payload.png {
                let data = NSData::with_bytes(png);
                set_any |= item.setData_forType(&data, pb_type_png());
            }
            if set_any {
                writers.push(ProtocolObject::from_retained(item));
            }
        }

        for path in &payload.file_paths {
            let ns_path = NSString::from_str(&path.to_string_lossy());
            let url = NSURL::fileURLWithPath(&ns_path);
            writers.push(ProtocolObject::from_retained(url));
        }

        if writers.is_empty() {
            return false;
        }

        pb.clearContents();
        let array = NSArray::from_retained_slice(&writers);
        pb.writeObjects(&array)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn unique_pasteboard_roundtrips_all_representations_without_touching_general() {
            let pb = NSPasteboard::pasteboardWithUniqueName();
            let png_bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
            let payload = RichClipboardPayload::build(|p| {
                p.plain_text = Some("Hello Lumina".to_string());
                p.html = Some("<b>Hello</b> <em>Lumina</em>".to_string());
                p.rtf = Some(r"{\rtf1\ansi Hello Lumina}".to_string());
                p.png = Some(png_bytes.clone());
                p.file_paths = vec![
                    PathBuf::from("/tmp/lumina_a.txt"),
                    PathBuf::from("/tmp/lumina_b.png"),
                ];
            });

            assert!(write_rich_to(&pb, &payload));

            let read_back = read_rich_from(&pb);
            assert_eq!(read_back.plain_text.as_deref(), Some("Hello Lumina"));
            assert_eq!(
                read_back.html.as_deref(),
                Some("<b>Hello</b> <em>Lumina</em>")
            );
            assert_eq!(read_back.rtf.as_deref(), Some(r"{\rtf1\ansi Hello Lumina}"));
            assert_eq!(read_back.png.as_deref(), Some(png_bytes.as_slice()));
            assert_eq!(
                read_back.file_paths,
                vec![
                    PathBuf::from("/tmp/lumina_a.txt"),
                    PathBuf::from("/tmp/lumina_b.png"),
                ]
            );
        }

        #[test]
        fn empty_payload_returns_false() {
            let pb = NSPasteboard::pasteboardWithUniqueName();
            assert!(!write_rich_to(&pb, &RichClipboardPayload::default()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_builder_and_is_empty() {
        let empty = RichClipboardPayload::default();
        assert!(empty.is_empty());

        let populated = RichClipboardPayload::build(|p| {
            p.plain_text = Some("plain".to_string());
            p.html = Some("<p>plain</p>".to_string());
        });
        assert!(!populated.is_empty());
        assert_eq!(populated.plain_text.as_deref(), Some("plain"));
        assert_eq!(populated.html.as_deref(), Some("<p>plain</p>"));

        let modified = populated.with(|p| {
            p.file_paths.push(PathBuf::from("/tmp/example.txt"));
        });
        assert_eq!(modified.file_paths.len(), 1);
    }
}
