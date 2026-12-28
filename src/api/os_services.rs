//! Cross-platform OS services APIs (rich clipboard payloads, outbound OS
//! drag-and-drop, native spell checking, and user notifications).
//!
//! All types and functions in this module are compiled unconditionally on every
//! target (including `wasm32`, Linux, Windows, Android, and iOS) so applications
//! can integrate OS services without target-specific `#[cfg]` boilerplate.
//! [`send_notification`] delivers natively on macOS (`UNUserNotificationCenter`),
//! Linux (`org.freedesktop.Notifications` over D-Bus), and Windows (WinRT
//! `ToastNotificationManager`) while keeping `lumina` `unsafe_code = "forbid"`;
//! rich clipboard, outbound drag, and spell checking delegate to
//! `lumina-macos-shell` on macOS and return clean no-op /
//! `Err(NotificationError::Unsupported)` results on unsupported targets.

use std::ops::Range;
use std::path::PathBuf;

/// Multi-representation clipboard payload exchanged with the OS clipboard.
///
/// On macOS, writing a [`RichClipboardPayload`] clears `NSPasteboard` once and
/// publishes all populated UTIs (`public.utf8-plain-text`, `public.html`,
/// `public.rtf`, `public.png`, and `public.file-url`) atomically so rich editors
/// receive HTML/RTF while terminals receive plain text and Finder receives file
/// URLs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RichClipboardPayload {
    /// Plain UTF-8 text.
    pub plain_text: Option<String>,
    /// HTML markup.
    pub html: Option<String>,
    /// Rich Text Format document.
    pub rtf: Option<String>,
    /// PNG-encoded image bytes.
    pub png: Option<Vec<u8>>,
    /// Local filesystem paths.
    pub file_paths: Vec<PathBuf>,
}

impl RichClipboardPayload {
    /// Creates an empty [`RichClipboardPayload`].
    pub fn new() -> Self {
        Self::default()
    }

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

    /// Returns `true` when no representation is populated.
    pub fn is_empty(&self) -> bool {
        self.plain_text.is_none()
            && self.html.is_none()
            && self.rtf.is_none()
            && self.png.is_none()
            && self.file_paths.is_empty()
    }
}

/// A single item exported from Lumina into an OS outbound drag-and-drop session.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OutboundDragItem {
    /// Plain UTF-8 text.
    Text(String),
    /// A URL string.
    Url(String),
    /// A local filesystem path.
    File(PathBuf),
}

/// Permitted drop operation advertised by an outbound OS drag source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DragOperation {
    /// Copy the dragged item at the destination.
    Copy,
    /// Move the dragged item to the destination.
    Move,
    /// Create a link/reference at the destination.
    Link,
}

/// Configuration and items for an outbound OS drag-and-drop session started via
/// [`Renderer::begin_outbound_drag`](crate::Renderer::begin_outbound_drag).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OutboundDragPayload {
    /// Items carried by the OS dragging session.
    pub items: Vec<OutboundDragItem>,
    /// Allowed drop operations (defaults to `[DragOperation::Copy]`).
    pub operations: Vec<DragOperation>,
    /// Optional human-readable label describing the dragged item(s).
    pub label: Option<String>,
}

impl Default for OutboundDragPayload {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            operations: vec![DragOperation::Copy],
            label: None,
        }
    }
}

impl OutboundDragPayload {
    /// Creates an empty [`OutboundDragPayload`] with default `[DragOperation::Copy]`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds an [`OutboundDragPayload`] by mutating [`Self::default`] inside `f`.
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

    /// Appends an [`OutboundDragItem`] to [`Self::items`].
    pub fn with_item(mut self, item: OutboundDragItem) -> Self {
        self.items.push(item);
        self
    }

    /// Appends a plain-text item to [`Self::items`].
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.items.push(OutboundDragItem::Text(text.into()));
        self
    }

    /// Appends a URL item to [`Self::items`].
    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.items.push(OutboundDragItem::Url(url.into()));
        self
    }

    /// Appends a local file path to [`Self::items`].
    pub fn with_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.items.push(OutboundDragItem::File(path.into()));
        self
    }

    /// Replaces [`Self::operations`].
    pub fn with_operations(mut self, ops: impl IntoIterator<Item = DragOperation>) -> Self {
        self.operations = ops.into_iter().collect();
        self
    }

    /// Sets [`Self::label`].
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// UTF-8 byte range of a misspelled word returned by [`SpellChecker::check_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SpellRange {
    /// Inclusive UTF-8 byte start offset (guaranteed on a char boundary).
    pub start: usize,
    /// Exclusive UTF-8 byte end offset (guaranteed on a char boundary).
    pub end: usize,
}

impl SpellRange {
    /// Creates a [`SpellRange`] from UTF-8 byte offsets.
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// Returns `self.start..self.end`.
    #[inline]
    pub const fn byte_range(&self) -> Range<usize> {
        self.start..self.end
    }

    /// Returns `true` if `byte_offset` lies within `[start, end]`.
    #[inline]
    pub const fn contains_offset(&self, byte_offset: usize) -> bool {
        byte_offset >= self.start && byte_offset <= self.end
    }
}

/// Cross-platform handle to the host OS spell checker.
///
/// Backed by `NSSpellChecker` on macOS and safe no-ops on targets without a
/// native spell-checking integration.
pub struct SpellChecker;

impl SpellChecker {
    /// Checks `text` for misspelled words, returning exact UTF-8 byte ranges.
    ///
    /// Pass `language: Some("en_US")` to pin a language or `None` to use the
    /// user's OS spelling language preference.
    pub fn check_text(text: &str, language: Option<&str>) -> Vec<SpellRange> {
        #[cfg(target_os = "macos")]
        {
            lumina_macos_shell::check_spelling(text, language)
                .into_iter()
                .map(|r| SpellRange::new(r.start, r.end))
                .collect()
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (text, language);
            Vec::new()
        }
    }

    /// Returns ranked spelling suggestions for `range` within `text`.
    pub fn guesses(text: &str, range: SpellRange, language: Option<&str>) -> Vec<String> {
        #[cfg(target_os = "macos")]
        {
            lumina_macos_shell::guesses_for_range(text, range.start, range.end, language)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (text, range, language);
            Vec::new()
        }
    }

    /// Adds `word` to the user's learned-words dictionary.
    pub fn learn_word(word: &str) -> bool {
        #[cfg(target_os = "macos")]
        {
            lumina_macos_shell::learn_word(word)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = word;
            false
        }
    }

    /// Marks `word` as ignored for the current application session.
    pub fn ignore_word(word: &str) -> bool {
        #[cfg(target_os = "macos")]
        {
            lumina_macos_shell::ignore_word(word)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = word;
            false
        }
    }
}

/// Payload for a native OS user notification delivered via [`send_notification`].
///
/// Supported natively across desktop targets while keeping `lumina`
/// `unsafe_code = "forbid"`:
/// - **macOS**: `UNUserNotificationCenter` (via `lumina-macos-shell`)
/// - **Linux**: FreeDesktop `org.freedesktop.Notifications` over D-Bus (`zbus`)
/// - **Windows**: WinRT `ToastNotificationManager` (`ToastGeneric` XML)
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Notification {
    /// Primary notification title.
    pub title: String,
    /// Optional secondary subtitle shown beneath the title.
    pub subtitle: Option<String>,
    /// Main notification body text.
    pub body: String,
    /// Whether to play the default system notification sound (`true` by default).
    pub sound: bool,
    /// Optional request identifier for replacing an existing notification.
    pub identifier: Option<String>,
}

impl Default for Notification {
    fn default() -> Self {
        Self {
            title: String::new(),
            subtitle: None,
            body: String::new(),
            sound: true,
            identifier: None,
        }
    }
}

impl Notification {
    /// Creates a notification with `title` and `body` and default sound enabled.
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            ..Self::default()
        }
    }

    /// Builds a [`Notification`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut notification = Self::default();
        f(&mut notification);
        notification
    }

    /// Returns a modified copy of `self` after running `f`.
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Sets [`Self::subtitle`].
    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Sets [`Self::sound`].
    pub fn with_sound(mut self, sound: bool) -> Self {
        self.sound = sound;
        self
    }

    /// Sets [`Self::identifier`].
    pub fn with_identifier(mut self, identifier: impl Into<String>) -> Self {
        self.identifier = Some(identifier.into());
        self
    }
}

/// Error returned by [`send_notification`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NotificationError {
    /// Native notifications are not supported on the current target.
    #[error("native notifications are not supported on this target")]
    Unsupported,
    /// macOS `UNUserNotificationCenter` requires a bundled `.app` with a
    /// `CFBundleIdentifier` (for example, bare `cargo run` binaries return this).
    #[error("macOS UserNotifications requires a bundled .app with a CFBundleIdentifier")]
    UnbundledApp,
    /// The user denied notification permission for this application.
    #[error("notification permission was denied by the user")]
    PermissionDenied,
    /// The OS notification center rejected or failed to deliver the notification.
    #[error("notification delivery failed: {0}")]
    DeliveryFailed(String),
}

/// Sends a native OS user notification.
///
/// Delivered natively on desktop platforms with zero `unsafe` in `lumina`
/// (`unsafe_code = "forbid"`):
/// - **macOS**: delegates to `UNUserNotificationCenter` via
///   `lumina-macos-shell` and cleanly returns
///   `Err(NotificationError::UnbundledApp)` when the process is not launched
///   from a `.app` bundle.
/// - **Linux**: sends an `org.freedesktop.Notifications.Notify` D-Bus call via
///   `zbus` on a dedicated bounded-timeout worker thread (safe to call from
///   inside an active Tokio runtime), mapping `identifier` to a deterministic
///   non-zero `replaces_id` and `sound = false` to the `"suppress-sound"` hint.
/// - **Windows**: builds an XML-escaped `ToastGeneric` payload and delivers it
///   through WinRT `XmlDocument` and `ToastNotificationManager` (setting
///   `ToastNotification::SetTag` when `identifier` is provided and
///   `<audio silent="true"/>` when `sound` is `false`).
/// - **Other targets** (`wasm32`, iOS, Android, etc.): returns
///   `Err(NotificationError::Unsupported)`.
pub fn send_notification(notification: &Notification) -> Result<(), NotificationError> {
    crate::platform::notifications::send(notification)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_service_builders_compose_cleanly() {
        let rich = RichClipboardPayload::build(|p| {
            p.plain_text = Some("Hello".to_string());
            p.html = Some("<b>Hello</b>".to_string());
        });
        assert!(!rich.is_empty());
        assert_eq!(rich.plain_text.as_deref(), Some("Hello"));
        assert_eq!(rich.html.as_deref(), Some("<b>Hello</b>"));

        let drag = OutboundDragPayload::new()
            .with_text("Hello")
            .with_url("https://lumina-rs.org")
            .with_file("/tmp/demo.txt")
            .with_operations([DragOperation::Copy, DragOperation::Link])
            .with_label("Demo drag");
        assert_eq!(drag.items.len(), 3);
        assert_eq!(drag.operations.len(), 2);
        assert_eq!(drag.label.as_deref(), Some("Demo drag"));

        let range = SpellRange::new(4, 8);
        assert_eq!(range.byte_range(), 4..8);
        assert!(range.contains_offset(4));
        assert!(range.contains_offset(8));
        assert!(!range.contains_offset(9));

        let notif = Notification::new("Lumina", "Ready")
            .with_subtitle("OS Services")
            .with_sound(false)
            .with_identifier("lumina.test");
        assert_eq!(notif.title, "Lumina");
        assert_eq!(notif.subtitle.as_deref(), Some("OS Services"));
        assert!(!notif.sound);
        assert_eq!(notif.identifier.as_deref(), Some("lumina.test"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn send_notification_returns_unbundled_app_in_cargo_test() {
        let notif = Notification::new("Test", "Unbundled");
        assert_eq!(
            send_notification(&notif),
            Err(NotificationError::UnbundledApp)
        );
    }
}
