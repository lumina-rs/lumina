//! Linux reader: the XDG desktop portal's Settings interface, whose
//! `SettingChanged` signal announces a change to any key it reads. Its
//! standard keys under `org.freedesktop.appearance` are the colour scheme,
//! contrast, reduced motion, and accent colour; there is no transparency key,
//! so transparency reads as no preference. Text scaling is read from GNOME's
//! `org.gnome.desktop.interface` `text-scaling-factor` key.
//!
//! The standard keys are younger than the desktops that answer them: GNOME's
//! portal added `contrast` in 2024 and `reduced-motion` late in 2025, KDE's
//! added `reduced-motion` late in 2025 and has no `contrast`. The same portal
//! also publishes each desktop's own settings, so where a standard key is
//! missing, the desktop's own one stands in: GNOME's `high-contrast`, from
//! which its portal derives `contrast`, and `enable-animations`, which its
//! accessibility panel's Reduce Animation switch set before GNOME had a
//! reduced-motion setting of its own; KDE's `AnimationDurationFactor`, from
//! which its portal derives `reduced-motion`. A standard key, once reported,
//! wins: GNOME now counts `enable-animations` a performance switch, not a
//! preference.
//!
//! Every D-Bus call runs on a watcher's own thread, never the caller's. rfd
//! compiles zbus with tokio, and zbus's blocking calls then run a tokio
//! runtime of their own, which panics on a thread already inside an app's
//! runtime. The watcher's thread is inside none, so zbus drives its I/O with
//! async-io there.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures_lite::StreamExt;
use zbus::proxy;
use zbus::zvariant::{OwnedValue, Value};

use super::Wake;
use crate::api::{
    Color, ColorScheme, ContrastPreference, MotionPreference, SystemPreferences,
    TransparencyPreference,
};

const APPEARANCE: &str = "org.freedesktop.appearance";
const GNOME_INTERFACE: &str = "org.gnome.desktop.interface";
const GNOME_ACCESSIBILITY: &str = "org.gnome.desktop.a11y.interface";
const KDE_GLOBALS: &str = "org.kde.kdeglobals.KDE";

/// Every namespace holding a key the reader reads.
const NAMESPACES: [&str; 4] = [
    APPEARANCE,
    GNOME_INTERFACE,
    GNOME_ACCESSIBILITY,
    KDE_GLOBALS,
];

/// How long a renderer waits, from the moment its watcher starts, for the
/// portal's first reading before it draws with the defaults.
pub(crate) const FIRST_READING_TIMEOUT: Duration = Duration::from_millis(250);

/// Every key in a namespace, by namespace: `ReadAll`'s answer.
type Namespaces = HashMap<String, HashMap<String, OwnedValue>>;

#[proxy(
    interface = "org.freedesktop.portal.Settings",
    default_service = "org.freedesktop.portal.Desktop",
    default_path = "/org/freedesktop/portal/desktop",
    gen_blocking = false
)]
trait Settings {
    /// Every key under each of `namespaces`. In the interface since its first
    /// version, unlike `ReadOne`.
    fn read_all(&self, namespaces: &[&str]) -> zbus::Result<Namespaces>;

    #[zbus(signal)]
    fn setting_changed(&self, namespace: &str, key: &str, value: Value<'_>) -> zbus::Result<()>;
}

/// Every axis as the portal reports it, read through a watcher that is
/// stopped once it answers: the defaults where there is no portal, or where
/// it has not answered within [`FIRST_READING_TIMEOUT`].
pub(crate) fn detect() -> SystemPreferences {
    Watcher::start().first_reading()
}

/// What the portal has reported of the keys the reader reads. A standard key
/// is `None` until the portal reports it; the desktops' own keys read as
/// their defaults until then.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Reported {
    color_scheme: Option<ColorScheme>,
    contrast: Option<ContrastPreference>,
    motion: Option<MotionPreference>,
    accent_color: Option<Color>,
    text_scale: Option<f32>,
    /// GNOME's `enable-animations` is off.
    gnome_animations_off: bool,
    /// GNOME's `high-contrast` is on.
    gnome_high_contrast: bool,
    /// KDE's `AnimationDurationFactor` is 0: every animation is instant.
    kde_animations_off: bool,
}

/// Parses an XDG portal `accent-color` value: a D-Bus `(ddd)` sRGB tuple with
/// every channel finite and within `[0.0, 1.0]`. Per the XDG spec, any
/// out-of-range channel means "no accent colour".
fn parse_accent_color(value: &Value<'_>) -> Option<Color> {
    let Value::Structure(structure) = value else {
        return None;
    };
    let [Value::F64(r), Value::F64(g), Value::F64(b)] = structure.fields() else {
        return None;
    };
    if ![*r, *g, *b]
        .into_iter()
        .all(|c| c.is_finite() && (0.0..=1.0).contains(&c))
    {
        return None;
    }
    Some(Color::srgb(*r as f32, *g as f32, *b as f32))
}

impl Reported {
    /// Takes one setting. The standard reads an unknown level as 0, no
    /// preference, and a value of the wrong type reads so too; a key the
    /// reader does not read changes nothing.
    fn take(&mut self, namespace: &str, key: &str, value: &Value<'_>) {
        let level = match value {
            Value::U32(level) => *level,
            _ => 0,
        };
        match (namespace, key) {
            // 2 is "prefer light"; 0, no preference, is light too, as CSS's
            // `prefers-color-scheme` reads it.
            (APPEARANCE, "color-scheme") => {
                self.color_scheme = Some(if level == 1 {
                    ColorScheme::Dark
                } else {
                    ColorScheme::Light
                });
            }
            (APPEARANCE, "contrast") => {
                self.contrast = Some(if level == 1 {
                    ContrastPreference::More
                } else {
                    ContrastPreference::NoPreference
                });
            }
            (APPEARANCE, "reduced-motion") => {
                self.motion = Some(if level == 1 {
                    MotionPreference::Reduce
                } else {
                    MotionPreference::NoPreference
                });
            }
            (APPEARANCE, "accent-color") => {
                self.accent_color = parse_accent_color(value);
            }
            (GNOME_INTERFACE, "enable-animations") => {
                self.gnome_animations_off = matches!(value, Value::Bool(false));
            }
            (GNOME_INTERFACE, "text-scaling-factor") => {
                self.text_scale = match value {
                    Value::F64(factor) if factor.is_finite() && *factor > 0.0 => {
                        Some(crate::api::sanitize_text_scale(*factor as f32))
                    }
                    _ => None,
                };
            }
            (GNOME_ACCESSIBILITY, "high-contrast") => {
                self.gnome_high_contrast = matches!(value, Value::Bool(true));
            }
            // kdeglobals holds text. Exactly 0, as KDE's own portal tests it:
            // any other factor still animates, only faster or slower. KDE's
            // portal announces no change to this key (Plasma 6.8, watched on
            // the bus), so on a KDE with no `reduced-motion` a change shows
            // at the next start, or sooner where the GTK backend announces
            // the `enable-animations` KDE writes beside it.
            (KDE_GLOBALS, "AnimationDurationFactor") => {
                self.kde_animations_off = matches!(
                    value,
                    Value::Str(factor) if factor.as_str().trim().parse::<f64>().is_ok_and(|factor| factor == 0.0)
                );
            }
            _ => {}
        }
    }

    /// Takes every setting in a `ReadAll` answer.
    fn take_all(&mut self, namespaces: &Namespaces) {
        for (namespace, keys) in namespaces {
            for (key, value) in keys {
                self.take(namespace, key, value);
            }
        }
    }

    /// The preferences: each standard key the portal reports, and where it
    /// reports none, the desktop's own.
    fn preferences(&self) -> SystemPreferences {
        let desktop_motion = if self.gnome_animations_off || self.kde_animations_off {
            MotionPreference::Reduce
        } else {
            MotionPreference::NoPreference
        };
        let desktop_contrast = if self.gnome_high_contrast {
            ContrastPreference::More
        } else {
            ContrastPreference::NoPreference
        };
        SystemPreferences::new()
            .with_color_scheme(self.color_scheme.unwrap_or_default())
            .with_motion(self.motion.unwrap_or(desktop_motion))
            .with_transparency(TransparencyPreference::NoPreference)
            .with_contrast(self.contrast.unwrap_or(desktop_contrast))
            .with_text_scale(self.text_scale.unwrap_or(1.0))
            .with_accent_color(self.accent_color)
    }
}

/// Reads the portal on a thread of its own and follows its `SettingChanged`
/// signal there. Dropping it stops the thread and waits for it to end.
pub(crate) struct Watcher {
    shared: Arc<Shared>,
    started: Instant,
    /// Never sent on: closing it ends the thread.
    stop: async_channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    /// Starts reading the session bus's portal.
    pub(crate) fn start() -> Self {
        Self::start_with(zbus::Connection::session())
    }

    /// Starts reading the portal on the connection `connect` makes, which is
    /// polled on the watcher's thread.
    fn start_with(
        connect: impl Future<Output = zbus::Result<zbus::Connection>> + Send + 'static,
    ) -> Self {
        let started = Instant::now();
        let shared = Arc::new(Shared::default());
        let (stop, stopped) = async_channel::bounded::<()>(1);
        let watched = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("lumina-preferences".into())
            .spawn(move || {
                futures_lite::future::block_on(futures_lite::future::or(
                    async {
                        // Err once the watcher closes the channel: that is the
                        // stop.
                        let _ = stopped.recv().await;
                    },
                    watch(connect, &watched),
                ));
                // However it ended, no first reading is coming any more.
                watched.answer();
            });
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(error) => {
                tracing::warn!(%error, "no thread to read the settings portal on: display preferences read as defaults");
                shared.answer();
                None
            }
        };
        Self {
            shared,
            started,
            stop,
            thread,
        }
    }

    /// The portal's first reading, waited for until [`FIRST_READING_TIMEOUT`]
    /// after the watcher started; the defaults past it, or where there is no
    /// portal. A first reading that comes later arrives as a change.
    pub(crate) fn first_reading(&self) -> SystemPreferences {
        let remaining = FIRST_READING_TIMEOUT.saturating_sub(self.started.elapsed());
        let state = self.shared.lock();
        let (mut state, _) = self
            .shared
            .answered
            .wait_timeout_while(state, remaining, |state| !state.answered)
            .unwrap_or_else(PoisonError::into_inner);
        if !state.answered {
            tracing::info!(
                timeout = ?FIRST_READING_TIMEOUT,
                "the settings portal has not answered: display preferences read as defaults until it does"
            );
        }
        // The caller holds this reading now; only what differs from it is a
        // change.
        state.changed = false;
        state.reported.preferences()
    }

    /// Calls `wake` on the watcher's thread whenever the portal announces a
    /// change, replacing any earlier one.
    pub(crate) fn set_wake(&self, wake: Wake) {
        self.shared.lock().wake = Some(wake);
    }

    /// Clears the wake hook, dropping any window reference it holds.
    pub(crate) fn clear_wake(&self) {
        self.shared.lock().wake = None;
    }

    /// The portal's reading, if it changed since the last call (or since
    /// [`first_reading`](Self::first_reading)).
    pub(crate) fn take_change(&self) -> Option<SystemPreferences> {
        let mut state = self.shared.lock();
        std::mem::take(&mut state.changed).then(|| state.reported.preferences())
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.close();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::warn!("the settings portal's watcher thread panicked");
        }
    }
}

/// What a watcher and its thread share.
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// Notified when the first reading arrives or will not.
    answered: Condvar,
}

#[derive(Default)]
struct State {
    reported: Reported,
    /// The first reading has arrived, or it never will.
    answered: bool,
    /// The preferences differ from the ones the watcher's owner last took.
    changed: bool,
    wake: Option<Wake>,
}

impl Shared {
    /// No code panics while holding the lock, so a poisoned one holds a whole
    /// state.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies `update` to what the portal has reported. Preferences that
    /// change are noted for the owner, who is woken outside the lock.
    fn update(&self, update: impl FnOnce(&mut Reported)) {
        let wake = {
            let mut state = self.lock();
            let before = state.reported.preferences();
            update(&mut state.reported);
            if state.reported.preferences() == before {
                None
            } else {
                state.changed = true;
                state.wake.clone()
            }
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    fn answer(&self) {
        self.lock().answered = true;
        self.answered.notify_all();
    }
}

/// Reads the portal, then follows its changes until the connection ends.
async fn watch(connect: impl Future<Output = zbus::Result<zbus::Connection>>, shared: &Shared) {
    if let Err(error) = follow(connect, shared).await {
        tracing::info!(%error, "no settings portal: display preferences read as defaults");
    }
}

async fn follow(
    connect: impl Future<Output = zbus::Result<zbus::Connection>>,
    shared: &Shared,
) -> zbus::Result<()> {
    let connection = connect.await?;
    let settings = SettingsProxy::new(&connection).await?;
    // Subscribed before the read, so a change made between the two still
    // arrives. A signal carries the whole value, so one that only restates
    // the read changes nothing. Every namespace's signals: the reader's keys
    // span four, and a setting changes at the pace a person changes it.
    let mut changes = settings.receive_setting_changed().await?;
    let namespaces = settings.read_all(&NAMESPACES).await?;
    shared.update(|reported| reported.take_all(&namespaces));
    shared.answer();
    while let Some(change) = changes.next().await {
        match change.args() {
            Ok(args) => {
                shared.update(|reported| reported.take(args.namespace, args.key, &args.value))
            }
            Err(error) => {
                tracing::debug!(%error, "skipped a SettingChanged signal that does not parse")
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "portal_tests.rs"]
mod tests;
