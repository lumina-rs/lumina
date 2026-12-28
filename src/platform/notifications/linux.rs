//! Linux desktop notifications over D-Bus (`org.freedesktop.Notifications`).
//!
//! Pure payload formatting, deterministic `replaces_id` hashing, and bounded
//! worker-thread timeout orchestration compile on every host in tests so macOS
//! and Windows hosts exercise the Linux notification pipeline directly.
//!
//! Every D-Bus call runs on a dedicated short-lived worker thread, never the
//! caller's: `rfd` compiles `zbus` with `tokio`, so driving a blocking call on
//! a thread already inside an app's Tokio runtime would panic.

use std::sync::mpsc;
use std::time::Duration;

use crate::api::{Notification, NotificationError};

/// Maximum wall-clock time to wait for `org.freedesktop.Notifications.Notify`
/// before cancelling the worker and returning [`NotificationError::DeliveryFailed`].
pub(super) const DBUS_NOTIFY_TIMEOUT: Duration = Duration::from_secs(2);

/// FreeDesktop Notifications protocol sentinel instructing the daemon to
/// choose its own default expiration duration.
const EXPIRE_SERVER_DEFAULT: i32 = -1;

/// 32-bit FNV-1a offset basis used for deterministic `identifier` →
/// `replaces_id` mapping.
const FNV1A_32_OFFSET_BASIS: u32 = 0x811c_9dc5;

/// 32-bit FNV-1a prime.
const FNV1A_32_PRIME: u32 = 0x0100_0193;

/// Validated arguments ready to send over `org.freedesktop.Notifications.Notify`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PreparedLinuxNotification {
    pub(super) app_name: String,
    pub(super) replaces_id: u32,
    pub(super) summary: String,
    pub(super) body: String,
    pub(super) suppress_sound: bool,
    pub(super) expire_timeout: i32,
}

impl PreparedLinuxNotification {
    pub(super) fn from_notification(notification: &Notification, app_name: String) -> Self {
        Self {
            app_name,
            replaces_id: replaces_id_for(notification.identifier.as_deref()),
            summary: notification.title.clone(),
            body: compose_body(notification.subtitle.as_deref(), &notification.body),
            suppress_sound: !notification.sound,
            expire_timeout: EXPIRE_SERVER_DEFAULT,
        }
    }
}

/// Combines optional `subtitle` and `body` into the single FreeDesktop `body`
/// string.
pub(super) fn compose_body(subtitle: Option<&str>, body: &str) -> String {
    match subtitle {
        Some(sub) if !sub.is_empty() => {
            if body.is_empty() {
                sub.to_owned()
            } else {
                format!("{sub}\n{body}")
            }
        }
        _ => body.to_owned(),
    }
}

/// Maps an optional caller identifier to a FreeDesktop `replaces_id`.
///
/// Returns `0` when absent or empty (meaning "allocate a fresh notification
/// ID"), or a deterministic non-zero `u32` FNV-1a hash so repeated calls with
/// the same identifier replace the prior notification in place.
pub(super) fn replaces_id_for(identifier: Option<&str>) -> u32 {
    match identifier {
        Some(id) if !id.is_empty() => nonzero_replaces_id(fnv1a_32(id.as_bytes())),
        _ => 0,
    }
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash = FNV1A_32_OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(FNV1A_32_PRIME);
    }
    hash
}

/// FreeDesktop reserves `0` for "do not replace", so a zero hash remaps to `1`.
const fn nonzero_replaces_id(hash: u32) -> u32 {
    if hash == 0 { 1 } else { hash }
}

/// Executes `work` on a dedicated worker thread outside any caller async
/// runtime and waits at most `timeout` for its outcome.
///
/// When `timeout` elapses, invokes `cancel` so the worker can abort its pending
/// I/O and exit instead of leaking a blocked thread.
pub(super) fn run_worker_with_timeout<F, C>(
    timeout: Duration,
    cancel: C,
    work: F,
) -> Result<(), NotificationError>
where
    F: FnOnce() -> Result<(), NotificationError> + Send + 'static,
    C: FnOnce(),
{
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("lumina-notify".into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .map_err(|err| {
            NotificationError::DeliveryFailed(format!(
                "failed to spawn notification worker thread: {err}"
            ))
        })?;

    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            cancel();
            Err(NotificationError::DeliveryFailed(format!(
                "D-Bus notification timed out after {} ms",
                timeout.as_millis()
            )))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(NotificationError::DeliveryFailed(
            "notification worker thread exited before reporting a result".to_owned(),
        )),
    }
}

#[cfg(target_os = "linux")]
mod dbus {
    use std::collections::HashMap;
    use std::future::Future;
    use std::time::Duration;

    use zbus::proxy;
    use zbus::zvariant::Value;

    use super::{DBUS_NOTIFY_TIMEOUT, PreparedLinuxNotification, run_worker_with_timeout};
    use crate::api::{Notification, NotificationError};

    #[proxy(
        interface = "org.freedesktop.Notifications",
        default_service = "org.freedesktop.Notifications",
        default_path = "/org/freedesktop/Notifications",
        gen_blocking = false
    )]
    trait Notifications {
        #[allow(clippy::too_many_arguments)]
        fn notify(
            &self,
            app_name: &str,
            replaces_id: u32,
            app_icon: &str,
            summary: &str,
            body: &str,
            actions: &[&str],
            hints: HashMap<&str, Value<'_>>,
            expire_timeout: i32,
        ) -> zbus::Result<u32>;
    }

    pub(in crate::platform::notifications) fn send(
        notification: &Notification,
    ) -> Result<(), NotificationError> {
        let prepared = PreparedLinuxNotification::from_notification(
            notification,
            super::super::current_app_name(),
        );
        send_over(zbus::Connection::session(), prepared, DBUS_NOTIFY_TIMEOUT)
    }

    pub(super) fn send_over(
        connect: impl Future<Output = zbus::Result<zbus::Connection>> + Send + 'static,
        prepared: PreparedLinuxNotification,
        timeout: Duration,
    ) -> Result<(), NotificationError> {
        let (stop_tx, stop_rx) = async_channel::bounded::<()>(1);
        run_worker_with_timeout(
            timeout,
            move || {
                stop_tx.close();
            },
            move || {
                futures_lite::future::block_on(futures_lite::future::or(
                    async {
                        // Closing `stop_tx` resolves `recv()` with `Err`,
                        // cancelling the pending D-Bus call on timeout.
                        let _ = stop_rx.recv().await;
                        Err(NotificationError::DeliveryFailed(format!(
                            "D-Bus notification timed out after {} ms",
                            timeout.as_millis()
                        )))
                    },
                    deliver_over(connect, prepared),
                ))
            },
        )
    }

    async fn deliver_over(
        connect: impl Future<Output = zbus::Result<zbus::Connection>>,
        prepared: PreparedLinuxNotification,
    ) -> Result<(), NotificationError> {
        let connection = connect
            .await
            .map_err(|err| NotificationError::DeliveryFailed(err.to_string()))?;
        let proxy = NotificationsProxy::new(&connection)
            .await
            .map_err(|err| NotificationError::DeliveryFailed(err.to_string()))?;

        let mut hints: HashMap<&str, Value<'_>> = HashMap::with_capacity(1);
        hints.insert("suppress-sound", Value::Bool(prepared.suppress_sound));

        let _id = proxy
            .notify(
                &prepared.app_name,
                prepared.replaces_id,
                "",
                &prepared.summary,
                &prepared.body,
                &[],
                hints,
                prepared.expire_timeout,
            )
            .await
            .map_err(|err| NotificationError::DeliveryFailed(err.to_string()))?;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub(super) use dbus::send;

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::super::resolve_app_name;
    use super::*;

    #[test]
    fn compose_body_handles_subtitle_and_body_combinations() {
        assert_eq!(
            compose_body(Some("Build Pipeline"), "All 42 tests passed"),
            "Build Pipeline\nAll 42 tests passed"
        );
        assert_eq!(compose_body(Some("Only Subtitle"), ""), "Only Subtitle");
        assert_eq!(compose_body(Some(""), "Only Body"), "Only Body");
        assert_eq!(compose_body(None, "Plain Body"), "Plain Body");
        assert_eq!(compose_body(None, ""), "");
    }

    #[test]
    fn replaces_id_is_zero_when_absent_and_deterministic_nonzero_when_present() {
        assert_eq!(replaces_id_for(None), 0);
        assert_eq!(replaces_id_for(Some("")), 0);

        let a1 = replaces_id_for(Some("lumina.build.status"));
        let a2 = replaces_id_for(Some("lumina.build.status"));
        let b = replaces_id_for(Some("lumina.deploy.status"));

        assert_ne!(a1, 0);
        assert_eq!(a1, a2);
        assert_ne!(a1, b);
        assert_eq!(nonzero_replaces_id(0), 1);
        assert_eq!(nonzero_replaces_id(42), 42);
    }

    #[test]
    fn prepared_notification_maps_summary_body_app_name_and_suppress_sound() {
        let silent = Notification::new("Export Complete", "Saved to disk")
            .with_subtitle("Renderer")
            .with_sound(false)
            .with_identifier("export.job");
        let prepared = PreparedLinuxNotification::from_notification(
            &silent,
            resolve_app_name(Some(Path::new("/usr/bin/lumina-editor"))),
        );
        assert_eq!(prepared.app_name, "lumina-editor");
        assert_eq!(prepared.summary, "Export Complete");
        assert_eq!(prepared.body, "Renderer\nSaved to disk");
        assert!(prepared.suppress_sound);
        assert_eq!(prepared.expire_timeout, -1);
        assert_ne!(prepared.replaces_id, 0);

        let audible = Notification::new("Alert", "Ping");
        let prepared_audible =
            PreparedLinuxNotification::from_notification(&audible, resolve_app_name(None));
        assert_eq!(prepared_audible.app_name, "Lumina");
        assert!(!prepared_audible.suppress_sound);
        assert_eq!(prepared_audible.replaces_id, 0);
        assert_eq!(prepared_audible.body, "Ping");
    }

    #[test]
    fn dbus_notify_timeout_cancels_worker_and_returns_delivery_failed() {
        assert_eq!(DBUS_NOTIFY_TIMEOUT, Duration::from_secs(2));

        let ok = run_worker_with_timeout(Duration::from_millis(200), || {}, || Ok(()));
        assert_eq!(ok, Ok(()));

        let cancelled = Arc::new(AtomicBool::new(false));
        let (unblock_tx, unblock_rx) = mpsc::channel::<()>();
        let cancelled_flag = Arc::clone(&cancelled);

        let err = run_worker_with_timeout(
            Duration::from_millis(25),
            move || {
                cancelled_flag.store(true, Ordering::SeqCst);
                let _ = unblock_tx.send(());
            },
            move || {
                let _ = unblock_rx.recv_timeout(Duration::from_secs(2));
                Ok(())
            },
        );

        assert!(cancelled.load(Ordering::SeqCst));
        match err {
            Err(NotificationError::DeliveryFailed(msg)) => {
                assert!(msg.contains("timed out"), "unexpected error message: {msg}");
            }
            other => panic!("expected DeliveryFailed timeout, got {other:?}"),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dbus_notify_p2p_round_trip_delivers_all_fields() {
        use std::collections::HashMap;
        use std::os::unix::net::UnixStream;
        use std::sync::Mutex;

        use zbus::connection::Builder;
        use zbus::zvariant::OwnedValue;

        #[derive(Default)]
        struct Recorded {
            app_name: String,
            replaces_id: u32,
            summary: String,
            body: String,
            suppress_sound: Option<bool>,
            expire_timeout: i32,
        }

        struct FakeDaemon {
            recorded: Arc<Mutex<Option<Recorded>>>,
        }

        #[zbus::interface(name = "org.freedesktop.Notifications")]
        impl FakeDaemon {
            #[allow(clippy::too_many_arguments)]
            fn notify(
                &self,
                app_name: String,
                replaces_id: u32,
                _app_icon: String,
                summary: String,
                body: String,
                _actions: Vec<String>,
                hints: HashMap<String, OwnedValue>,
                expire_timeout: i32,
            ) -> u32 {
                let suppress_sound = hints
                    .get("suppress-sound")
                    .and_then(|v| bool::try_from(v).ok());
                *self.recorded.lock().unwrap() = Some(Recorded {
                    app_name,
                    replaces_id,
                    summary,
                    body,
                    suppress_sound,
                    expire_timeout,
                });
                if replaces_id == 0 { 7 } else { replaces_id }
            }
        }

        let (client_sock, server_sock) = UnixStream::pair().unwrap();
        let recorded = Arc::new(Mutex::new(None));
        let daemon = FakeDaemon {
            recorded: Arc::clone(&recorded),
        };
        let guid = zbus::Guid::generate();

        let (done_tx, done_rx) = async_channel::bounded::<()>(1);
        let server_thread = std::thread::spawn(move || {
            futures_lite::future::block_on(async move {
                let _server = Builder::async_io_unix_stream(server_sock)
                    .server(guid)
                    .unwrap()
                    .p2p()
                    .serve_at("/org/freedesktop/Notifications", daemon)
                    .unwrap()
                    .build()
                    .await
                    .unwrap();
                let _ = done_rx.recv().await;
            });
        });

        let notif = Notification::new("Build", "Finished cleanly")
            .with_subtitle("CI")
            .with_sound(false)
            .with_identifier("ci.build");
        let prepared = PreparedLinuxNotification::from_notification(
            &notif,
            resolve_app_name(Some(Path::new("/bin/lumina"))),
        );
        let expected_id = prepared.replaces_id;

        let result = dbus::send_over(
            Builder::async_io_unix_stream(client_sock).p2p().build(),
            prepared,
            DBUS_NOTIFY_TIMEOUT,
        );
        done_tx.close();
        assert_eq!(result, Ok(()));

        let got = recorded
            .lock()
            .unwrap()
            .take()
            .expect("daemon received Notify");
        assert_eq!(got.app_name, "lumina");
        assert_eq!(got.replaces_id, expected_id);
        assert_eq!(got.summary, "Build");
        assert_eq!(got.body, "CI\nFinished cleanly");
        assert_eq!(got.suppress_sound, Some(true));
        assert_eq!(got.expire_timeout, -1);

        let _ = server_thread.join();
    }
}
