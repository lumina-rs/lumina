//! Native macOS `UNUserNotificationCenter` notification delivery.
//!
//! Guards against Apple's `NSInternalInconsistencyException` on unbundled
//! binaries (such as `cargo run` executables without a `.app` bundle
//! identifier) by verifying `NSBundle::mainBundle().bundleIdentifier()` before
//! ever touching `UNUserNotificationCenter`.

use std::fmt;

/// Payload for a native macOS user notification.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NotificationPayload {
    /// Primary notification title.
    pub title: String,
    /// Optional secondary subtitle shown beneath the title.
    pub subtitle: Option<String>,
    /// Main body text of the notification.
    pub body: String,
    /// Whether to play the default system notification sound (`true` by default).
    pub sound: bool,
    /// Optional stable request identifier (replaces any pending/delivered
    /// notification sharing the same ID; auto-generated UUID when `None`).
    pub identifier: Option<String>,
}

impl Default for NotificationPayload {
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

impl NotificationPayload {
    /// Creates a notification payload with `title` and `body` and default sound enabled.
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            ..Self::default()
        }
    }

    /// Builds a [`NotificationPayload`] by mutating [`Self::default`] inside `f`.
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
}

/// Failure modes returned by [`send_notification`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotificationError {
    /// Native notifications are not supported on the current platform.
    Unsupported,
    /// The running macOS process has no `.app` bundle identifier (for example,
    /// a bare `cargo run` binary), which `UNUserNotificationCenter` requires.
    UnbundledApp,
    /// The user denied notification permission for this application.
    PermissionDenied,
    /// `UNUserNotificationCenter` rejected or failed to schedule the request.
    DeliveryFailed(String),
}

impl fmt::Display for NotificationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => write!(f, "native notifications are not supported on this target"),
            Self::UnbundledApp => write!(
                f,
                "macOS UserNotifications requires a bundled .app with a CFBundleIdentifier"
            ),
            Self::PermissionDenied => write!(f, "notification permission was denied by the user"),
            Self::DeliveryFailed(msg) => write!(f, "notification delivery failed: {msg}"),
        }
    }
}

impl std::error::Error for NotificationError {}

/// Delivers `payload` via macOS `UNUserNotificationCenter`.
///
/// Checks `NSBundle::mainBundle().bundleIdentifier()` first so unbundled
/// binaries cleanly receive `Err(NotificationError::UnbundledApp)` instead of
/// triggering an uncaught Objective-C `NSInternalInconsistencyException`.
///
/// Returns `Err(NotificationError::Unsupported)` on non-macOS targets.
pub fn send_notification(payload: &NotificationPayload) -> Result<(), NotificationError> {
    #[cfg(target_os = "macos")]
    {
        macos_notifications::send_notification(payload)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = payload;
        Err(NotificationError::Unsupported)
    }
}

#[cfg(target_os = "macos")]
mod macos_notifications {
    use std::ptr::NonNull;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSBundle, NSError, NSString, NSUUID};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
        UNNotificationRequest, UNNotificationSettings, UNNotificationSound,
        UNUserNotificationCenter,
    };

    use super::{NotificationError, NotificationPayload};

    fn is_bundled_app() -> bool {
        NSBundle::mainBundle()
            .bundleIdentifier()
            .is_some_and(|id| !id.to_string().is_empty())
    }

    pub(super) fn send_notification(
        payload: &NotificationPayload,
    ) -> Result<(), NotificationError> {
        // CRITICAL: `UNUserNotificationCenter::currentNotificationCenter()`
        // raises an uncaught Obj-C `NSInternalInconsistencyException` when the
        // process has no `CFBundleIdentifier`.
        if !is_bundled_app() {
            return Err(NotificationError::UnbundledApp);
        }

        let center = UNUserNotificationCenter::currentNotificationCenter();

        let content = UNMutableNotificationContent::new();
        let title = NSString::from_str(&payload.title);
        content.setTitle(&title);
        if let Some(ref subtitle) = payload.subtitle {
            let ns_sub = NSString::from_str(subtitle);
            content.setSubtitle(&ns_sub);
        }
        let body = NSString::from_str(&payload.body);
        content.setBody(&body);
        if payload.sound {
            let sound = UNNotificationSound::defaultSound();
            content.setSound(Some(&sound));
        }

        let identifier = match payload.identifier {
            Some(ref id) if !id.is_empty() => NSString::from_str(id),
            _ => NSUUID::UUID().UUIDString(),
        };
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &identifier,
            &content,
            None,
        );

        // Query current authorization status on the XPC queue without blocking
        // on any user-facing permission prompt.
        let (status_tx, status_rx) = mpsc::channel::<UNAuthorizationStatus>();
        let status_tx = Arc::new(Mutex::new(Some(status_tx)));
        let status_block = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: `UNUserNotificationCenter` guarantees `settings` points to
            // a valid `UNNotificationSettings` instance for the block's duration.
            #[allow(unsafe_code)]
            let status = unsafe { settings.as_ref().authorizationStatus() };
            if let Ok(mut guard) = status_tx.lock()
                && let Some(tx) = guard.take()
            {
                let _ = tx.send(status);
            }
        });
        center.getNotificationSettingsWithCompletionHandler(&status_block);

        let status = status_rx
            .recv_timeout(Duration::from_millis(500))
            .unwrap_or(UNAuthorizationStatus::NotDetermined);

        match status {
            UNAuthorizationStatus::Denied => Err(NotificationError::PermissionDenied),
            UNAuthorizationStatus::Authorized
            | UNAuthorizationStatus::Provisional
            | UNAuthorizationStatus::Ephemeral => deliver_request(&center, &request),
            _ => {
                // First-run prompt is user-interactive; schedule delivery inside
                // the authorization completion block so the UI thread never blocks.
                let opts = UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound;
                let auth_block = RcBlock::new(move |granted: Bool, _err: *mut NSError| {
                    if granted.as_bool() {
                        let center = UNUserNotificationCenter::currentNotificationCenter();
                        center.addNotificationRequest_withCompletionHandler(&request, None);
                    }
                });
                center.requestAuthorizationWithOptions_completionHandler(opts, &auth_block);
                Ok(())
            }
        }
    }

    fn deliver_request(
        center: &UNUserNotificationCenter,
        request: &UNNotificationRequest,
    ) -> Result<(), NotificationError> {
        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        let tx = Arc::new(Mutex::new(Some(tx)));
        let block = RcBlock::new(move |err: *mut NSError| {
            let outcome = if err.is_null() {
                Ok(())
            } else {
                // SAFETY: Non-null `NSError*` provided by `UNUserNotificationCenter`
                // is valid for the duration of the completion handler.
                #[allow(unsafe_code)]
                let description = unsafe { (*err).localizedDescription().to_string() };
                Err(description)
            };
            if let Ok(mut guard) = tx.lock()
                && let Some(sender) = guard.take()
            {
                let _ = sender.send(outcome);
            }
        });
        center.addNotificationRequest_withCompletionHandler(request, Some(&block));
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(msg)) => Err(NotificationError::DeliveryFailed(msg)),
            Err(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_builders_and_error_display() {
        let payload = NotificationPayload::new("Build Done", "All checks passed").with(|p| {
            p.subtitle = Some("Lumina".to_string());
            p.sound = false;
            p.identifier = Some("lumina.build".to_string());
        });
        assert_eq!(payload.title, "Build Done");
        assert_eq!(payload.subtitle.as_deref(), Some("Lumina"));
        assert_eq!(payload.body, "All checks passed");
        assert!(!payload.sound);
        assert_eq!(payload.identifier.as_deref(), Some("lumina.build"));

        assert!(
            NotificationError::UnbundledApp
                .to_string()
                .contains("CFBundleIdentifier")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn unbundled_test_binary_returns_unbundled_app_without_crashing() {
        let payload = NotificationPayload::new("Test", "Unbundled cargo test binary");
        assert_eq!(
            send_notification(&payload),
            Err(NotificationError::UnbundledApp)
        );
    }
}
