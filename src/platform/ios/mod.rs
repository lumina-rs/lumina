//! iOS platform services (VoiceOver accessibility helpers, haptics,
//! `UIPasteboard`, share sheet, native document/photo pickers, `UIScene`
//! lifecycle bridge, and soft-keyboard IME).
//!
//! All service types and entry points in this module are compiled on every
//! target (including desktop, Android, and `wasm32`) so cross-platform apps
//! can call them without `#[cfg(target_os = "ios")]` boilerplate:
//! - On `target_os = "ios"`, calls delegate to `lumina-ios-platform` while
//!   keeping `lumina` strictly `unsafe_code = "forbid"`.
//! - On non-iOS targets, calls safely no-op (returning `false` / `None` or
//!   invoking picker callbacks immediately with `Unavailable`).
//!
//! Pure IME state-machine translation in the internal `ime` module compiles
//! on iOS and host tests (`#[cfg(test)]`) so every edit path is unit-tested
//! without an iOS Simulator.

use std::path::PathBuf;

use winit::raw_window_handle::HasWindowHandle;

#[cfg(any(target_os = "ios", all(test, not(target_arch = "wasm32"))))]
pub(crate) mod ime;

/// Default Uniform Type Identifier matching any file item (`"public.item"`).
pub const DEFAULT_DOCUMENT_UTI: &str = "public.item";

/// Tactile feedback pattern mapped to iOS UIKit feedback generators and
/// Android `HapticFeedbackConstants`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HapticKind {
    /// Light physical impact (`UIImpactFeedbackStyle::Light`).
    ImpactLight,
    /// Medium physical impact (`UIImpactFeedbackStyle::Medium`).
    ImpactMedium,
    /// Heavy physical impact (`UIImpactFeedbackStyle::Heavy`).
    ImpactHeavy,
    /// Soft, cushioned impact (`UIImpactFeedbackStyle::Soft`).
    ImpactSoft,
    /// Rigid, crisp impact (`UIImpactFeedbackStyle::Rigid`).
    ImpactRigid,
    /// Discrete UI selection tick (`UISelectionFeedbackGenerator`).
    Selection,
    /// Task succeeded (`UINotificationFeedbackType::Success`).
    NotificationSuccess,
    /// Task completed with a warning (`UINotificationFeedbackType::Warning`).
    NotificationWarning,
    /// Task failed (`UINotificationFeedbackType::Error`).
    NotificationError,
}

/// An item shared through the native iOS share sheet (`UIActivityViewController`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShareItem {
    /// Plain text string.
    Text(String),
    /// Web or custom-scheme URL string.
    Url(String),
    /// Local file path.
    File(PathBuf),
}

/// Configuration for [`present_document_picker`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MobileDocumentPickerConfig {
    /// Uniform Type Identifiers (UTIs) such as `"public.item"`,
    /// `"public.image"`, `"public.plain-text"`, or `"com.adobe.pdf"`.
    /// Defaults to `["public.item"]`.
    pub content_types: Vec<String>,
    /// Whether the user may select multiple documents in one session.
    pub allows_multiple: bool,
}

impl Default for MobileDocumentPickerConfig {
    fn default() -> Self {
        Self {
            content_types: vec![DEFAULT_DOCUMENT_UTI.to_string()],
            allows_multiple: false,
        }
    }
}

impl MobileDocumentPickerConfig {
    /// Creates a default document picker configuration (`["public.item"]`,
    /// single selection).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a [`MobileDocumentPickerConfig`] by mutating [`Self::default`]
    /// inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut config = Self::default();
        f(&mut config);
        config
    }

    /// Returns a modified copy of `self` after running `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Replaces the allowed UTI content types.
    #[must_use]
    pub fn with_content_types<I, S>(mut self, types: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.content_types = types.into_iter().map(Into::into).collect();
        self
    }

    /// Sets whether multiple documents can be selected at once.
    #[must_use]
    pub fn with_allows_multiple(mut self, allows_multiple: bool) -> Self {
        self.allows_multiple = allows_multiple;
        self
    }
}

/// Outcome delivered by [`present_document_picker`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MobilePickerResult {
    /// One or more document paths selected by the user.
    Selected(Vec<PathBuf>),
    /// The user dismissed or cancelled the picker.
    Cancelled,
    /// The picker is unavailable on this platform or could not be presented.
    Unavailable,
}

/// Outcome delivered by [`present_photo_picker`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MobilePhotoResult {
    /// Selected photo encoded as PNG bytes.
    SelectedPng(Vec<u8>),
    /// Selected photo file path on disk (fallback when PNG re-encoding fails).
    SelectedPath(PathBuf),
    /// The user dismissed or cancelled the picker.
    Cancelled,
    /// The photo picker is unavailable on this platform or could not be presented.
    Unavailable,
}

/// Installs the iOS `UIScene` → `UIApplication` notification bridge required by
/// `winit 0.30` in `UIApplicationSceneManifest` apps (enforced on iOS 27+).
#[cfg(target_os = "ios")]
pub fn install_scene_lifecycle_bridge() {
    lumina_ios_platform::install_scene_lifecycle_bridge();
}

/// Snapshot of active iOS assistive technologies reported by UIKit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct IosAccessibilityStatus {
    /// `true` when VoiceOver is running (`UIAccessibilityIsVoiceOverRunning`).
    pub voiceover_running: bool,
    /// `true` when Switch Control is running (`UIAccessibilityIsSwitchControlRunning`).
    pub switch_control_running: bool,
    /// `true` when Speak Screen is enabled (`UIAccessibilityIsSpeakScreenEnabled`).
    pub speak_screen_enabled: bool,
    /// `true` when AssistiveTouch is running (`UIAccessibilityIsAssistiveTouchRunning`).
    pub assistive_touch_running: bool,
}

impl IosAccessibilityStatus {
    /// Returns `true` if any queried iOS assistive technology is active.
    pub const fn any_active(&self) -> bool {
        self.voiceover_running
            || self.switch_control_running
            || self.speak_screen_enabled
            || self.assistive_touch_running
    }
}

/// Queries live iOS assistive-technology status (VoiceOver, Switch Control,
/// Speak Screen, AssistiveTouch).
///
/// Returns [`IosAccessibilityStatus::default`] on non-iOS targets.
pub fn accessibility_status() -> IosAccessibilityStatus {
    #[cfg(target_os = "ios")]
    {
        let status = lumina_ios_platform::accessibility_status();
        IosAccessibilityStatus {
            voiceover_running: status.voiceover_running,
            switch_control_running: status.switch_control_running,
            speak_screen_enabled: status.speak_screen_enabled,
            assistive_touch_running: status.assistive_touch_running,
        }
    }
    #[cfg(not(target_os = "ios"))]
    {
        IosAccessibilityStatus::default()
    }
}

/// Returns `true` when iOS VoiceOver is currently running.
///
/// Returns `false` on non-iOS targets.
pub fn is_voiceover_running() -> bool {
    accessibility_status().voiceover_running
}

/// Posts a spoken VoiceOver announcement on iOS via
/// `UIAccessibilityAnnouncementNotification`.
///
/// When `assertive` is `true`, uses `UIAccessibilityPriorityHigh`; otherwise
/// queues politely with `UIAccessibilityPriorityLow`. Returns `false` for
/// empty/whitespace-only text or on non-iOS targets.
pub fn post_accessibility_announcement(text: &str, assertive: bool) -> bool {
    #[cfg(target_os = "ios")]
    {
        let priority = if assertive {
            lumina_ios_platform::AnnouncementPriority::Assertive
        } else {
            lumina_ios_platform::AnnouncementPriority::Polite
        };
        lumina_ios_platform::post_announcement(text, priority)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (text, assertive);
        false
    }
}

/// Triggers a native haptic feedback pulse on iOS.
///
/// Returns `true` on iOS after dispatching to UIKit's feedback generator, or
/// `false` on non-iOS targets (safe no-op).
pub fn trigger_haptic(kind: HapticKind) -> bool {
    #[cfg(target_os = "ios")]
    {
        let mapped = match kind {
            HapticKind::ImpactLight => lumina_ios_platform::HapticKind::ImpactLight,
            HapticKind::ImpactMedium => lumina_ios_platform::HapticKind::ImpactMedium,
            HapticKind::ImpactHeavy => lumina_ios_platform::HapticKind::ImpactHeavy,
            HapticKind::ImpactSoft => lumina_ios_platform::HapticKind::ImpactSoft,
            HapticKind::ImpactRigid => lumina_ios_platform::HapticKind::ImpactRigid,
            HapticKind::Selection => lumina_ios_platform::HapticKind::Selection,
            HapticKind::NotificationSuccess => lumina_ios_platform::HapticKind::NotificationSuccess,
            HapticKind::NotificationWarning => lumina_ios_platform::HapticKind::NotificationWarning,
            HapticKind::NotificationError => lumina_ios_platform::HapticKind::NotificationError,
        };
        lumina_ios_platform::trigger_haptic(mapped)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = kind;
        false
    }
}

/// Reads plain text from the iOS general pasteboard (`UIPasteboard`).
///
/// Returns `None` on non-iOS targets.
pub fn clipboard_get_text() -> Option<String> {
    #[cfg(target_os = "ios")]
    {
        lumina_ios_platform::get_clipboard_text()
    }
    #[cfg(not(target_os = "ios"))]
    {
        None
    }
}

/// Writes plain text to the iOS general pasteboard (`UIPasteboard`).
///
/// Returns `false` on non-iOS targets.
pub fn clipboard_set_text(text: &str) -> bool {
    #[cfg(target_os = "ios")]
    {
        lumina_ios_platform::set_clipboard_text(text)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = text;
        false
    }
}

/// Reads a URL string from the iOS general pasteboard (`UIPasteboard`).
///
/// Returns `None` on non-iOS targets.
pub fn clipboard_get_url() -> Option<String> {
    #[cfg(target_os = "ios")]
    {
        lumina_ios_platform::get_clipboard_url()
    }
    #[cfg(not(target_os = "ios"))]
    {
        None
    }
}

/// Writes a URL string to the iOS general pasteboard (`UIPasteboard`).
///
/// Returns `false` if `url` is not a valid URL or on non-iOS targets.
pub fn clipboard_set_url(url: &str) -> bool {
    #[cfg(target_os = "ios")]
    {
        lumina_ios_platform::set_clipboard_url(url)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = url;
        false
    }
}

/// Reads the current pasteboard image encoded as PNG bytes on iOS.
///
/// Returns `None` on non-iOS targets.
pub fn clipboard_get_image_png() -> Option<Vec<u8>> {
    #[cfg(target_os = "ios")]
    {
        lumina_ios_platform::get_clipboard_image_png()
    }
    #[cfg(not(target_os = "ios"))]
    {
        None
    }
}

/// Writes a PNG-encoded image to the iOS general pasteboard (`UIPasteboard`).
///
/// Returns `false` if `png` is empty, fails decoding, or on non-iOS targets.
pub fn clipboard_set_image_png(png: &[u8]) -> bool {
    #[cfg(target_os = "ios")]
    {
        lumina_ios_platform::set_clipboard_image_png(png)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = png;
        false
    }
}

/// Clears all items from the iOS general pasteboard (`UIPasteboard`).
///
/// Returns `false` on non-iOS targets.
pub fn clipboard_clear() -> bool {
    #[cfg(target_os = "ios")]
    {
        lumina_ios_platform::clear_clipboard()
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

/// Presents the native iOS share sheet (`UIActivityViewController`) anchored to
/// `window`.
///
/// Returns `false` if `items` is empty, `window` has no UIKit presenter, or on
/// non-iOS targets.
pub fn present_share_sheet(window: &impl HasWindowHandle, items: &[ShareItem]) -> bool {
    if items.is_empty() {
        return false;
    }
    #[cfg(target_os = "ios")]
    {
        let mapped: Vec<lumina_ios_platform::ShareItem> = items
            .iter()
            .map(|item| match item {
                ShareItem::Text(s) => lumina_ios_platform::ShareItem::Text(s.clone()),
                ShareItem::Url(u) => lumina_ios_platform::ShareItem::Url(u.clone()),
                ShareItem::File(p) => lumina_ios_platform::ShareItem::File(p.clone()),
            })
            .collect();
        lumina_ios_platform::present_share_sheet(window, &mapped)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = window;
        false
    }
}

/// Presents the native iOS document picker (`UIDocumentPickerViewController`).
///
/// Returns `true` when presented (delivering one result to `on_complete`), or
/// invokes `on_complete(MobilePickerResult::Unavailable)` immediately and
/// returns `false` on non-iOS targets or when no UIKit presenter is available.
pub fn present_document_picker(
    window: &impl HasWindowHandle,
    config: &MobileDocumentPickerConfig,
    on_complete: impl FnOnce(MobilePickerResult) + Send + 'static,
) -> bool {
    #[cfg(target_os = "ios")]
    {
        let ios_cfg = lumina_ios_platform::DocumentPickerConfig::build(|c| {
            c.content_types = config.content_types.clone();
            c.allows_multiple = config.allows_multiple;
        });
        lumina_ios_platform::present_document_picker(window, &ios_cfg, move |res| {
            let mapped = match res {
                lumina_ios_platform::PickerResult::Selected(paths) => {
                    MobilePickerResult::Selected(paths)
                }
                lumina_ios_platform::PickerResult::Cancelled => MobilePickerResult::Cancelled,
                lumina_ios_platform::PickerResult::Unavailable => MobilePickerResult::Unavailable,
                _ => MobilePickerResult::Unavailable,
            };
            on_complete(mapped);
        })
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (window, config);
        on_complete(MobilePickerResult::Unavailable);
        false
    }
}

/// Presents the native iOS photo library picker (`UIImagePickerController`).
///
/// Returns `true` when presented (delivering one result to `on_complete`), or
/// invokes `on_complete(MobilePhotoResult::Unavailable)` immediately and
/// returns `false` on non-iOS targets or when the photo library cannot be
/// presented.
pub fn present_photo_picker(
    window: &impl HasWindowHandle,
    on_complete: impl FnOnce(MobilePhotoResult) + Send + 'static,
) -> bool {
    #[cfg(target_os = "ios")]
    {
        lumina_ios_platform::present_photo_picker(window, move |res| {
            let mapped = match res {
                lumina_ios_platform::PhotoPickerResult::SelectedPng(bytes) => {
                    MobilePhotoResult::SelectedPng(bytes)
                }
                lumina_ios_platform::PhotoPickerResult::SelectedPath(path) => {
                    MobilePhotoResult::SelectedPath(path)
                }
                lumina_ios_platform::PhotoPickerResult::Cancelled => MobilePhotoResult::Cancelled,
                lumina_ios_platform::PhotoPickerResult::Unavailable => {
                    MobilePhotoResult::Unavailable
                }
                _ => MobilePhotoResult::Unavailable,
            };
            on_complete(mapped);
        })
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = window;
        on_complete(MobilePhotoResult::Unavailable);
        false
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    struct DummyHandle;
    impl HasWindowHandle for DummyHandle {
        fn window_handle(
            &self,
        ) -> Result<winit::raw_window_handle::WindowHandle<'_>, winit::raw_window_handle::HandleError>
        {
            Err(winit::raw_window_handle::HandleError::Unavailable)
        }
    }

    #[test]
    fn mobile_document_picker_config_defaults_and_builders() {
        let cfg = MobileDocumentPickerConfig::default();
        assert_eq!(cfg, MobileDocumentPickerConfig::new());
        assert_eq!(cfg.content_types, vec![DEFAULT_DOCUMENT_UTI.to_string()]);
        assert!(!cfg.allows_multiple);

        let custom = MobileDocumentPickerConfig::build(|c| {
            c.allows_multiple = true;
            c.content_types = vec!["com.adobe.pdf".to_string()];
        })
        .with(|c| c.content_types.push("public.image".to_string()));
        assert!(custom.allows_multiple);
        assert_eq!(
            custom.content_types,
            vec!["com.adobe.pdf".to_string(), "public.image".to_string()]
        );

        let fluent = MobileDocumentPickerConfig::new()
            .with_content_types(["public.plain-text"])
            .with_allows_multiple(true);
        assert!(fluent.allows_multiple);
        assert_eq!(fluent.content_types, vec!["public.plain-text".to_string()]);
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn non_ios_mobile_services_are_safe_noops() {
        assert_eq!(accessibility_status(), IosAccessibilityStatus::default());
        assert!(!accessibility_status().any_active());
        assert!(!is_voiceover_running());
        assert!(!post_accessibility_announcement("Saved", false));
        assert!(!post_accessibility_announcement("Error", true));
        assert!(!trigger_haptic(HapticKind::Selection));
        assert_eq!(clipboard_get_text(), None);
        assert!(!clipboard_set_text("hello"));
        assert_eq!(clipboard_get_url(), None);
        assert!(!clipboard_set_url("https://lumina-rs.org"));
        assert_eq!(clipboard_get_image_png(), None);
        assert!(!clipboard_set_image_png(&[1, 2, 3]));
        assert!(!clipboard_clear());
        assert!(!present_share_sheet(&DummyHandle, &[]));
        assert!(!present_share_sheet(
            &DummyHandle,
            &[ShareItem::Text("hello".to_string())]
        ));

        let doc = Arc::new(Mutex::new(None));
        let doc_c = Arc::clone(&doc);
        assert!(!present_document_picker(
            &DummyHandle,
            &MobileDocumentPickerConfig::default(),
            move |r| {
                if let Ok(mut g) = doc_c.lock() {
                    *g = Some(r);
                }
            }
        ));
        assert_eq!(
            doc.lock().ok().and_then(|g| g.clone()),
            Some(MobilePickerResult::Unavailable)
        );

        let photo = Arc::new(Mutex::new(None));
        let photo_c = Arc::clone(&photo);
        assert!(!present_photo_picker(&DummyHandle, move |r| {
            if let Ok(mut g) = photo_c.lock() {
                *g = Some(r);
            }
        }));
        assert_eq!(
            photo.lock().ok().and_then(|g| g.clone()),
            Some(MobilePhotoResult::Unavailable)
        );
    }
}
