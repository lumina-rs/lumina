//! Android platform services (haptics, `ClipboardManager`, Share Sheet,
//! `WindowInsets`, and soft-keyboard IME).
//!
//! All service types and entry points in this module are compiled on every
//! target (including desktop, iOS, and `wasm32`) so cross-platform apps can
//! call them without `#[cfg(target_os = "android")]` boilerplate:
//! - On `target_os = "android"`, calls delegate to `lumina-android-platform`
//!   using the registered active `AndroidApp` handle while keeping `lumina`
//!   strictly `unsafe_code = "forbid"`.
//! - On non-Android targets, calls safely no-op (returning `false` / `None`).
//!
//! Pure IME state-machine translation in the internal `ime` module compiles on
//! Android and host tests (`#[cfg(test)]`) so every edit path is unit-tested
//! without an emulator.

#[cfg(any(target_os = "android", all(test, not(target_arch = "wasm32"))))]
pub(crate) mod ime;

pub use crate::platform::ios::{
    HapticKind, MobileDocumentPickerConfig, MobilePhotoResult, MobilePickerResult,
};

/// Default MIME type matching any openable document (`"*/*"`).
pub const DEFAULT_DOCUMENT_MIME: &str = "*/*";

/// Snapshot of active Android accessibility services reported by
/// `AccessibilityManager`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AndroidAccessibilityStatus {
    /// `true` when any Android accessibility service is enabled
    /// (`AccessibilityManager.isEnabled`).
    pub accessibility_enabled: bool,
    /// `true` when touch exploration (e.g., TalkBack) is enabled
    /// (`AccessibilityManager.isTouchExplorationEnabled`).
    pub touch_exploration_enabled: bool,
}

impl AndroidAccessibilityStatus {
    /// Returns `true` if any queried Android accessibility service is active.
    pub const fn any_active(&self) -> bool {
        self.accessibility_enabled || self.touch_exploration_enabled
    }
}

/// Queries live Android accessibility service status from `AccessibilityManager`.
///
/// Returns [`AndroidAccessibilityStatus::default`] on non-Android targets or
/// when no active `AndroidApp` is registered.
pub fn accessibility_status() -> AndroidAccessibilityStatus {
    #[cfg(target_os = "android")]
    {
        let Some(app) = active_android_app() else {
            return AndroidAccessibilityStatus::default();
        };
        let status = lumina_android_platform::accessibility_status(&app);
        AndroidAccessibilityStatus {
            accessibility_enabled: status.accessibility_enabled,
            touch_exploration_enabled: status.touch_exploration_enabled,
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        AndroidAccessibilityStatus::default()
    }
}

/// Returns `true` when Android TalkBack / touch exploration is running.
///
/// Returns `false` on non-Android targets.
pub fn is_talkback_running() -> bool {
    accessibility_status().touch_exploration_enabled
}

/// Posts a spoken accessibility announcement on Android via
/// `AccessibilityManager` (`AccessibilityEvent.TYPE_ANNOUNCEMENT`).
///
/// Returns `false` for empty/whitespace-only text, when Android accessibility
/// is inactive, or on non-Android targets.
pub fn post_accessibility_announcement(text: &str, assertive: bool) -> bool {
    #[cfg(target_os = "android")]
    {
        let Some(app) = active_android_app() else {
            return false;
        };
        let priority = if assertive {
            lumina_android_platform::AnnouncementPriority::Assertive
        } else {
            lumina_android_platform::AnnouncementPriority::Polite
        };
        lumina_android_platform::post_announcement(&app, text, priority)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (text, assertive);
        false
    }
}

#[cfg(target_os = "android")]
static ACTIVE_ANDROID_APP: std::sync::Mutex<
    Option<winit::platform::android::activity::AndroidApp>,
> = std::sync::Mutex::new(None);

/// Registers the active Android `AndroidApp` handle so engine platform
/// services (`SystemPreferences`, haptics, clipboard, share sheet) can reach
/// the running `Activity` without threading `&AndroidApp` through every call
/// site.
///
/// Called automatically when [`Renderer`](crate::backend::Renderer) attaches
/// its winit event loop on Android; embedders driving
/// [`Compositor`](crate::compositor::Compositor) directly can call this once
/// from `android_main`.
#[cfg(target_os = "android")]
pub fn register_android_app(app: winit::platform::android::activity::AndroidApp) {
    if let Ok(mut guard) = ACTIVE_ANDROID_APP.lock() {
        *guard = Some(app);
    }
}

/// Returns the most recently registered `AndroidApp` handle, if any.
#[cfg(target_os = "android")]
pub(crate) fn active_android_app() -> Option<winit::platform::android::activity::AndroidApp> {
    ACTIVE_ANDROID_APP
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
}

/// Payload shared through Android's native Share Sheet (`Intent.ACTION_SEND`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AndroidSharePayload {
    /// Text body passed via `Intent.EXTRA_TEXT`.
    pub text: Option<String>,
    /// Optional subject line passed via `Intent.EXTRA_SUBJECT`.
    pub subject: Option<String>,
    /// Optional chooser dialog title passed to `Intent.createChooser`.
    pub chooser_title: Option<String>,
}

impl AndroidSharePayload {
    /// Creates an empty [`AndroidSharePayload`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds an [`AndroidSharePayload`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut payload = Self::default();
        f(&mut payload);
        payload
    }

    /// Returns a modified copy of `self` after running `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Sets the shared text body (`Intent.EXTRA_TEXT`).
    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Sets the optional share subject (`Intent.EXTRA_SUBJECT`).
    #[must_use]
    pub fn with_subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// Sets the optional chooser sheet title.
    #[must_use]
    pub fn with_chooser_title(mut self, title: impl Into<String>) -> Self {
        self.chooser_title = Some(title.into());
        self
    }

    /// Returns `true` when the payload carries non-empty text to share.
    pub fn has_content(&self) -> bool {
        self.text.as_deref().is_some_and(|t| !t.is_empty())
    }
}

/// Triggers a native Android haptic feedback pulse via
/// `DecorView.performHapticFeedback(int)`.
///
/// Returns `true` on Android when an active `AndroidApp` is registered and the
/// system performed the feedback, or `false` on non-Android targets (safe no-op).
pub fn trigger_haptic(kind: HapticKind) -> bool {
    #[cfg(target_os = "android")]
    {
        let Some(app) = active_android_app() else {
            return false;
        };
        let mapped = match kind {
            HapticKind::ImpactLight => lumina_android_platform::HapticKind::ImpactLight,
            HapticKind::ImpactMedium => lumina_android_platform::HapticKind::ImpactMedium,
            HapticKind::ImpactHeavy => lumina_android_platform::HapticKind::ImpactHeavy,
            HapticKind::ImpactSoft => lumina_android_platform::HapticKind::ImpactSoft,
            HapticKind::ImpactRigid => lumina_android_platform::HapticKind::ImpactRigid,
            HapticKind::Selection => lumina_android_platform::HapticKind::Selection,
            HapticKind::NotificationSuccess => {
                lumina_android_platform::HapticKind::NotificationSuccess
            }
            HapticKind::NotificationWarning => {
                lumina_android_platform::HapticKind::NotificationWarning
            }
            HapticKind::NotificationError => lumina_android_platform::HapticKind::NotificationError,
        };
        lumina_android_platform::trigger_haptic(&app, mapped)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = kind;
        false
    }
}

/// Reads plain text from Android's system clipboard (`ClipboardManager`).
///
/// Returns `None` on non-Android targets or when the clipboard is empty.
pub fn clipboard_get_text() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        let app = active_android_app()?;
        lumina_android_platform::get_clipboard_text(&app)
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

/// Writes plain text to Android's system clipboard (`ClipboardManager`).
///
/// Returns `false` on non-Android targets or if no active `AndroidApp` is
/// registered.
pub fn clipboard_set_text(text: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        let Some(app) = active_android_app() else {
            return false;
        };
        lumina_android_platform::set_clipboard_text(&app, text)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = text;
        false
    }
}

/// Writes HTML paired with a plain-text fallback to Android's system clipboard
/// (`ClipData.newHtmlText`).
///
/// Returns `false` on non-Android targets or if no active `AndroidApp` is
/// registered.
pub fn clipboard_set_html(html: &str, plain_text: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        let Some(app) = active_android_app() else {
            return false;
        };
        lumina_android_platform::set_clipboard_html(&app, html, plain_text)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (html, plain_text);
        false
    }
}

/// Clears Android's system clipboard (`ClipboardManager`).
///
/// Returns `false` on non-Android targets or if no active `AndroidApp` is
/// registered.
pub fn clipboard_clear() -> bool {
    #[cfg(target_os = "android")]
    {
        let Some(app) = active_android_app() else {
            return false;
        };
        lumina_android_platform::clear_clipboard(&app)
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// Presents Android's native Share Sheet (`Intent.ACTION_SEND` wrapped in
/// `Intent.createChooser`).
///
/// Returns `false` if `payload` has no non-empty text, if no active
/// `AndroidApp` is registered, or on non-Android targets.
pub fn present_share_sheet(payload: &AndroidSharePayload) -> bool {
    if !payload.has_content() {
        return false;
    }
    #[cfg(target_os = "android")]
    {
        let Some(app) = active_android_app() else {
            return false;
        };
        let mapped = lumina_android_platform::SharePayload::build(|p| {
            p.text = payload.text.clone();
            p.subject = payload.subject.clone();
            p.chooser_title = payload.chooser_title.clone();
        });
        lumina_android_platform::present_share_sheet(&app, &mapped)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = payload;
        false
    }
}

/// Presents Android's Storage Access Framework document picker
/// (`Intent.ACTION_OPEN_DOCUMENT`).
///
/// Accepts MIME types (e.g. `"application/pdf"`, `"image/*"`) or common Apple
/// UTIs (e.g. `"public.item"`, `"com.adobe.pdf"`) in
/// [`MobileDocumentPickerConfig::content_types`]. Selected `content://` URIs
/// are copied into the app's cache directory before invoking `on_result` with
/// local paths. On non-Android targets or when no active `AndroidApp` is
/// registered, invokes `on_result(MobilePickerResult::Unavailable)` immediately
/// and returns `false`.
pub fn present_document_picker(
    config: &MobileDocumentPickerConfig,
    on_result: impl FnOnce(MobilePickerResult) + Send + 'static,
) -> bool {
    #[cfg(target_os = "android")]
    {
        let Some(app) = active_android_app() else {
            on_result(MobilePickerResult::Unavailable);
            return false;
        };
        let mapped = lumina_android_platform::DocumentPickerConfig::build(|c| {
            c.content_types = config.content_types.clone();
            c.allows_multiple = config.allows_multiple;
        });
        lumina_android_platform::present_document_picker(&app, &mapped, move |res| {
            let converted = match res {
                lumina_android_platform::PickerResult::Selected(paths) => {
                    MobilePickerResult::Selected(paths)
                }
                lumina_android_platform::PickerResult::Cancelled => MobilePickerResult::Cancelled,
                lumina_android_platform::PickerResult::Unavailable => {
                    MobilePickerResult::Unavailable
                }
                _ => MobilePickerResult::Unavailable,
            };
            on_result(converted);
        })
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = config;
        on_result(MobilePickerResult::Unavailable);
        false
    }
}

/// Presents Android's native Photo Picker (`MediaStore.ACTION_PICK_IMAGES` on
/// API 33+, falling back to `Intent.ACTION_OPEN_DOCUMENT` with `"image/*"` on
/// API 26–32).
///
/// On non-Android targets or when no active `AndroidApp` is registered,
/// invokes `on_result(MobilePhotoResult::Unavailable)` immediately and returns
/// `false`.
pub fn present_photo_picker(on_result: impl FnOnce(MobilePhotoResult) + Send + 'static) -> bool {
    #[cfg(target_os = "android")]
    {
        let Some(app) = active_android_app() else {
            on_result(MobilePhotoResult::Unavailable);
            return false;
        };
        lumina_android_platform::present_photo_picker(&app, move |res| {
            let converted = match res {
                lumina_android_platform::PhotoPickerResult::SelectedPath(path) => {
                    MobilePhotoResult::SelectedPath(path)
                }
                lumina_android_platform::PhotoPickerResult::Cancelled => {
                    MobilePhotoResult::Cancelled
                }
                lumina_android_platform::PhotoPickerResult::Unavailable => {
                    MobilePhotoResult::Unavailable
                }
                _ => MobilePhotoResult::Unavailable,
            };
            on_result(converted);
        })
    }
    #[cfg(not(target_os = "android"))]
    {
        on_result(MobilePhotoResult::Unavailable);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_accessibility_status_defaults_inactive() {
        let status = AndroidAccessibilityStatus::default();
        assert!(!status.accessibility_enabled);
        assert!(!status.touch_exploration_enabled);
        assert!(!status.any_active());
    }

    #[test]
    fn android_share_payload_defaults_and_builders() {
        let empty = AndroidSharePayload::default();
        assert_eq!(empty, AndroidSharePayload::new());
        assert!(!empty.has_content());

        let blank = AndroidSharePayload::new().with_text("");
        assert!(!blank.has_content());

        let built = AndroidSharePayload::build(|p| {
            p.text = Some("https://lumina-rs.org".to_string());
            p.subject = Some("Lumina".to_string());
        })
        .with(|p| {
            p.chooser_title = Some("Share link".to_string());
        });
        assert!(built.has_content());
        assert_eq!(built.text.as_deref(), Some("https://lumina-rs.org"));
        assert_eq!(built.subject.as_deref(), Some("Lumina"));
        assert_eq!(built.chooser_title.as_deref(), Some("Share link"));

        let fluent = AndroidSharePayload::new()
            .with_text("Hello")
            .with_subject("Greeting")
            .with_chooser_title("Share via");
        assert!(fluent.has_content());
        assert_eq!(fluent.text.as_deref(), Some("Hello"));
        assert_eq!(fluent.subject.as_deref(), Some("Greeting"));
        assert_eq!(fluent.chooser_title.as_deref(), Some("Share via"));
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn non_android_services_are_safe_noops() {
        for kind in [
            HapticKind::ImpactLight,
            HapticKind::ImpactMedium,
            HapticKind::ImpactHeavy,
            HapticKind::ImpactSoft,
            HapticKind::ImpactRigid,
            HapticKind::Selection,
            HapticKind::NotificationSuccess,
            HapticKind::NotificationWarning,
            HapticKind::NotificationError,
        ] {
            assert!(!trigger_haptic(kind), "{kind:?}");
        }
        assert_eq!(clipboard_get_text(), None);
        assert!(!clipboard_set_text("hello"));
        assert!(!clipboard_set_html("<b>hello</b>", "hello"));
        assert!(!clipboard_clear());
        assert!(!present_share_sheet(&AndroidSharePayload::default()));
        assert!(!present_share_sheet(
            &AndroidSharePayload::new().with_text("hello")
        ));
        assert_eq!(
            accessibility_status(),
            AndroidAccessibilityStatus::default()
        );
        assert!(!is_talkback_running());
        assert!(!post_accessibility_announcement("Saved", false));

        let (tx_doc, rx_doc) = std::sync::mpsc::channel();
        assert!(!present_document_picker(
            &MobileDocumentPickerConfig::default(),
            move |res| {
                let _ = tx_doc.send(res);
            }
        ));
        assert_eq!(rx_doc.recv().ok(), Some(MobilePickerResult::Unavailable));

        let (tx_photo, rx_photo) = std::sync::mpsc::channel();
        assert!(!present_photo_picker(move |res| {
            let _ = tx_photo.send(res);
        }));
        assert_eq!(rx_photo.recv().ok(), Some(MobilePhotoResult::Unavailable));
    }
}
