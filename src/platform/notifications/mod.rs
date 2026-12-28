//! Safe cross-platform native desktop notification delivery.
//!
//! Dispatches [`crate::api::send_notification`] to each desktop OS's native
//! notification center while keeping `lumina` strictly `unsafe_code = "forbid"`:
//! - **macOS**: `UNUserNotificationCenter` via `lumina-macos-shell` (with
//!   unbundled `.app` detection)
//! - **Linux**: FreeDesktop `org.freedesktop.Notifications` over D-Bus via
//!   `zbus` on a dedicated worker thread
//! - **Windows**: WinRT `XmlDocument` + `ToastNotificationManager` via
//!   `windows` 0.62
//! - **Other targets** (`wasm32`, iOS, Android, etc.):
//!   `Err(NotificationError::Unsupported)`

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(any(target_os = "windows", test))]
mod windows;

#[cfg(any(target_os = "linux", target_os = "windows", test))]
use std::path::Path;

use crate::api::{Notification, NotificationError};

/// Fallback application identifier used when the current executable path
/// cannot be resolved or has no usable filename stem.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(super) const FALLBACK_APP_NAME: &str = "Lumina";

/// Delivers `notification` through the host OS notification service.
#[cfg(target_os = "macos")]
pub(crate) fn send(notification: &Notification) -> Result<(), NotificationError> {
    let payload = lumina_macos_shell::NotificationPayload::build(|p| {
        p.title = notification.title.clone();
        p.subtitle = notification.subtitle.clone();
        p.body = notification.body.clone();
        p.sound = notification.sound;
        p.identifier = notification.identifier.clone();
    });
    lumina_macos_shell::send_notification(&payload).map_err(|err| match err {
        lumina_macos_shell::NotificationError::Unsupported => NotificationError::Unsupported,
        lumina_macos_shell::NotificationError::UnbundledApp => NotificationError::UnbundledApp,
        lumina_macos_shell::NotificationError::PermissionDenied => {
            NotificationError::PermissionDenied
        }
        lumina_macos_shell::NotificationError::DeliveryFailed(msg) => {
            NotificationError::DeliveryFailed(msg)
        }
        _ => NotificationError::DeliveryFailed(err.to_string()),
    })
}

/// Delivers `notification` through the host OS notification service.
#[cfg(target_os = "linux")]
pub(crate) fn send(notification: &Notification) -> Result<(), NotificationError> {
    linux::send(notification)
}

/// Delivers `notification` through the host OS notification service.
#[cfg(target_os = "windows")]
pub(crate) fn send(notification: &Notification) -> Result<(), NotificationError> {
    windows::send(notification)
}

/// Delivers `notification` through the host OS notification service.
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) fn send(notification: &Notification) -> Result<(), NotificationError> {
    let _ = notification;
    Err(NotificationError::Unsupported)
}

/// Derives a non-empty application name from an executable path, falling back
/// to [`FALLBACK_APP_NAME`] when the path is absent or unusable.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(super) fn resolve_app_name(exe_path: Option<&Path>) -> String {
    let candidate = exe_path.and_then(|path| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                path.file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.trim().is_empty())
            })
    });
    match candidate {
        Some(name) => name.trim().to_owned(),
        None => FALLBACK_APP_NAME.to_owned(),
    }
}

/// Resolves the running executable's display/application name, or
/// [`FALLBACK_APP_NAME`] if unavailable.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(super) fn current_app_name() -> String {
    resolve_app_name(std::env::current_exe().ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_app_name_uses_executable_stem_and_falls_back_cleanly() {
        assert_eq!(
            resolve_app_name(Some(Path::new("/usr/local/bin/lumina-studio"))),
            "lumina-studio"
        );
        assert_eq!(resolve_app_name(Some(Path::new("my_app.exe"))), "my_app");
        assert_eq!(resolve_app_name(Some(Path::new(""))), FALLBACK_APP_NAME);
        assert_eq!(resolve_app_name(Some(Path::new("   "))), FALLBACK_APP_NAME);
        assert_eq!(resolve_app_name(None), FALLBACK_APP_NAME);
        assert!(!current_app_name().is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_unbundled_binary_returns_unbundled_app() {
        let notif = Notification::new("Lumina", "Unbundled host test");
        assert_eq!(send(&notif), Err(NotificationError::UnbundledApp));
    }
}
