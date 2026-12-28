//! Windows reader: WinRT's `UISettings` and `AccessibilitySettings`, read in
//! process and followed through their change events. The colour scheme is
//! the test Microsoft documents for desktop apps, dark where the system's
//! foreground colour is light; motion is Settings' Animation effects switch,
//! transparency its Transparency effects switch, contrast whether a contrast
//! theme is on, text scale is `UISettings::TextScaleFactor`, and accent colour
//! is `UISettings::GetColorValue(UIColorType::Accent)`.
//!
//! The system raises each event on a thread of its own, and the handler takes
//! a whole reading there, so a renderer learns of a change without a WinRT
//! call on any frame. Every handler reads every axis: which events a desktop
//! app is sent for a given switch is the system's choice, and a reading that
//! only restates the last changes nothing.
//!
//! Contrast has no event of its own here. `AccessibilitySettings`'
//! `HighContrastChanged` needs a `CoreWindow` on the subscribing thread, which
//! a desktop window never has, so subscribing fails with "Element not found";
//! switching a contrast theme on or off raises `ColorValuesChanged`, whose
//! handler reads the contrast and accent colour with everything else.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows::Foundation::TypedEventHandler;
use windows::UI::Color as WinColor;
use windows::UI::ViewManagement::{AccessibilitySettings, UIColorType, UISettings};
use windows::core::RuntimeType;

use super::Wake;
use crate::api::{
    Color, ColorScheme, ContrastPreference, MotionPreference, SystemPreferences,
    TransparencyPreference,
};

/// Every axis as the system reports it now: the defaults where WinRT's
/// settings cannot be created.
pub(crate) fn detect() -> SystemPreferences {
    read().unwrap_or_else(|error| {
        tracing::info!(%error, "no WinRT UI settings: display preferences read as defaults");
        SystemPreferences::default()
    })
}

fn read() -> windows::core::Result<SystemPreferences> {
    Ok(Settings::new()?.read())
}

/// The two WinRT objects the preferences are read from.
struct Settings {
    ui: UISettings,
    accessibility: AccessibilitySettings,
}

impl Settings {
    fn new() -> windows::core::Result<Self> {
        Ok(Self {
            ui: UISettings::new()?,
            accessibility: AccessibilitySettings::new()?,
        })
    }

    /// Each axis the system reports. One it fails to answer reads as its
    /// default rather than failing the others.
    fn read(&self) -> SystemPreferences {
        let motion = match self.ui.AnimationsEnabled() {
            Ok(false) => MotionPreference::Reduce,
            _ => MotionPreference::NoPreference,
        };
        let transparency = match self.ui.AdvancedEffectsEnabled() {
            Ok(false) => TransparencyPreference::Reduce,
            _ => TransparencyPreference::NoPreference,
        };
        // Windows' contrast themes raise contrast; none lowers it.
        let contrast = match self.accessibility.HighContrast() {
            Ok(true) => ContrastPreference::More,
            _ => ContrastPreference::NoPreference,
        };
        let color_scheme = self
            .ui
            .GetColorValue(UIColorType::Foreground)
            .map_or(ColorScheme::default(), scheme_with_foreground);
        let text_scale = self
            .ui
            .TextScaleFactor()
            .map_or(1.0, |factor| factor as f32);
        let accent_color = self
            .ui
            .GetColorValue(UIColorType::Accent)
            .ok()
            .map(accent_from_winrt);
        SystemPreferences::new()
            .with_color_scheme(color_scheme)
            .with_motion(motion)
            .with_transparency(transparency)
            .with_contrast(contrast)
            .with_text_scale(text_scale)
            .with_accent_color(accent_color)
    }
}

fn accent_from_winrt(color: WinColor) -> Color {
    Color::rgb(color.R, color.G, color.B)
}

/// The scheme whose text is `foreground`: dark where it is light. The test
/// Microsoft documents for desktop apps (`IsColorLight`): red, green and blue
/// weighted 2 : 5 : 1, light above half of full scale, 8 × 128.
fn scheme_with_foreground(foreground: WinColor) -> ColorScheme {
    let weighted =
        2 * u32::from(foreground.R) + 5 * u32::from(foreground.G) + u32::from(foreground.B);
    if weighted > 8 * 128 {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    }
}

/// Follows the system's settings through their change events, which are
/// raised on the system's threads. Dropping it removes its handlers.
pub(crate) struct Watcher {
    shared: Arc<Shared>,
    /// `None` where WinRT's settings cannot be created: nothing is followed.
    _subscriptions: Option<Subscriptions>,
}

impl Watcher {
    /// Subscribes to the UI settings' change events. The first
    /// [`read`](Self::read) comes after, so a change made between the two is
    /// still followed.
    pub(crate) fn start() -> Self {
        let shared = Arc::new(Shared::default());
        let subscriptions = Subscriptions::subscribe(&shared)
            .inspect_err(|error| {
                tracing::info!(%error, "no WinRT UI settings: display preferences read as defaults");
            })
            .ok();
        Self {
            shared,
            _subscriptions: subscriptions,
        }
    }

    /// Reads the system now. The caller holds this reading; only what
    /// differs from it is a change.
    pub(crate) fn read(&self) -> SystemPreferences {
        self.shared.take_reading(read_or_default)
    }

    /// Calls `wake` on the system's thread whenever a change event brings a
    /// reading that differs from the last, replacing any earlier one.
    pub(crate) fn set_wake(&self, wake: Wake) {
        self.shared.lock().wake = Some(wake);
    }

    /// Clears the wake hook, dropping any window reference it holds.
    pub(crate) fn clear_wake(&self) {
        self.shared.lock().wake = None;
    }

    /// The latest reading, if a change event brought one that differs from
    /// what the caller last took.
    pub(crate) fn take_change(&self) -> Option<SystemPreferences> {
        self.shared.take_change()
    }
}

/// A reading where the watcher has already reported that WinRT is missing,
/// so its failure says nothing new.
fn read_or_default() -> SystemPreferences {
    read().unwrap_or_default()
}

/// What a watcher and its handlers share.
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    reading: SystemPreferences,
    /// The reading differs from the one the watcher's owner last took.
    changed: bool,
    wake: Option<Wake>,
}

impl Shared {
    /// No code panics while holding the lock, so a poisoned one holds a whole
    /// state.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a reading for a change event. It is read under the lock: two
    /// events racing on two threads read one after the other, so the reading
    /// kept is the later one. One that differs from the last is noted for
    /// the owner, who is woken outside the lock.
    fn refresh(&self, read: impl FnOnce() -> SystemPreferences) {
        let wake = {
            let mut state = self.lock();
            let reading = read();
            if reading == state.reading {
                None
            } else {
                state.reading = reading;
                state.changed = true;
                state.wake.clone()
            }
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    /// The latest reading, if it differs from what the owner last took.
    fn take_change(&self) -> Option<SystemPreferences> {
        let mut state = self.lock();
        std::mem::take(&mut state.changed).then_some(state.reading)
    }

    /// Takes a reading for the owner, who holds it from now on: nothing is
    /// left to report as a change.
    fn take_reading(&self, read: impl FnOnce() -> SystemPreferences) -> SystemPreferences {
        let mut state = self.lock();
        state.reading = read();
        state.changed = false;
        state.reading
    }
}

/// The watcher's handlers on the settings that raise them. An event whose
/// subscription failed has no token and is not followed.
struct Subscriptions {
    ui: UISettings,
    color_values: Option<i64>,
    advanced_effects: Option<i64>,
    animations: Option<i64>,
    text_scale: Option<i64>,
}

impl Subscriptions {
    fn subscribe(shared: &Arc<Shared>) -> windows::core::Result<Self> {
        let ui = UISettings::new()?;
        Ok(Self {
            color_values: token(
                "ColorValuesChanged",
                ui.ColorValuesChanged(&handler(shared)),
            ),
            advanced_effects: token(
                "AdvancedEffectsEnabledChanged",
                ui.AdvancedEffectsEnabledChanged(&handler(shared)),
            ),
            animations: token(
                "AnimationsEnabledChanged",
                ui.AnimationsEnabledChanged(&handler(shared)),
            ),
            text_scale: token(
                "TextScaleFactorChanged",
                ui.TextScaleFactorChanged(&handler(shared)),
            ),
            ui,
        })
    }
}

impl Drop for Subscriptions {
    fn drop(&mut self) {
        let removed = [
            (
                "ColorValuesChanged",
                self.color_values
                    .map(|token| self.ui.RemoveColorValuesChanged(token)),
            ),
            (
                "AdvancedEffectsEnabledChanged",
                self.advanced_effects
                    .map(|token| self.ui.RemoveAdvancedEffectsEnabledChanged(token)),
            ),
            (
                "AnimationsEnabledChanged",
                self.animations
                    .map(|token| self.ui.RemoveAnimationsEnabledChanged(token)),
            ),
            (
                "TextScaleFactorChanged",
                self.text_scale
                    .map(|token| self.ui.RemoveTextScaleFactorChanged(token)),
            ),
        ];
        for (event, removal) in removed {
            if let Some(Err(error)) = removal {
                tracing::debug!(%error, event, "a display-preference handler could not be removed");
            }
        }
    }
}

/// A handler that takes a whole reading whenever its event is raised. It
/// reads through settings of its own: holding the watcher's would make each
/// handler keep alive the object that holds it.
fn handler<Sender, Args>(shared: &Arc<Shared>) -> TypedEventHandler<Sender, Args>
where
    Sender: RuntimeType + 'static,
    Args: RuntimeType + 'static,
{
    let shared = Arc::clone(shared);
    TypedEventHandler::new(move |_, _| {
        shared.refresh(read_or_default);
        Ok(())
    })
}

fn token(event: &'static str, subscribed: windows::core::Result<i64>) -> Option<i64> {
    subscribed
        .inspect_err(|error| {
            tracing::info!(%error, event, "a display-preference change event is not followed");
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    const REDUCED: SystemPreferences = SystemPreferences::new()
        .with_color_scheme(ColorScheme::Dark)
        .with_motion(MotionPreference::Reduce)
        .with_transparency(TransparencyPreference::Reduce)
        .with_contrast(ContrastPreference::More)
        .with_text_scale(1.5)
        .with_accent_color(Some(Color::rgb(0, 120, 212)));

    fn rgb(r: u8, g: u8, b: u8) -> WinColor {
        WinColor {
            A: 255,
            R: r,
            G: g,
            B: b,
        }
    }

    #[test]
    fn winrt_accent_maps_srgb_channels() {
        assert_eq!(accent_from_winrt(rgb(0, 120, 212)), Color::rgb(0, 120, 212));
    }

    /// A shared state whose wake counts its calls.
    fn counted() -> (Shared, Arc<AtomicUsize>) {
        let shared = Shared::default();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        shared.lock().wake = Some(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        (shared, wakes)
    }

    #[test]
    fn a_light_foreground_is_the_dark_scheme() {
        // Windows' own foregrounds: white in dark mode, black in light.
        assert_eq!(
            scheme_with_foreground(rgb(255, 255, 255)),
            ColorScheme::Dark
        );
        assert_eq!(scheme_with_foreground(rgb(0, 0, 0)), ColorScheme::Light);
        // 2 × 128 + 5 × 128 + 128 is exactly 8 × 128, which is not light.
        assert_eq!(
            scheme_with_foreground(rgb(128, 128, 128)),
            ColorScheme::Light
        );
        assert_eq!(
            scheme_with_foreground(rgb(128, 129, 128)),
            ColorScheme::Dark
        );
        // Green weighs most: a pure green foreground is light, a pure red or
        // blue one is not.
        assert_eq!(scheme_with_foreground(rgb(0, 255, 0)), ColorScheme::Dark);
        assert_eq!(scheme_with_foreground(rgb(255, 0, 0)), ColorScheme::Light);
        assert_eq!(scheme_with_foreground(rgb(0, 0, 255)), ColorScheme::Light);
    }

    #[test]
    fn a_changed_reading_wakes_once_and_is_taken_once() {
        let (shared, wakes) = counted();
        shared.refresh(|| REDUCED);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(shared.take_change(), Some(REDUCED));
        assert_eq!(shared.take_change(), None);
    }

    #[test]
    fn a_restated_reading_wakes_nothing() {
        let (shared, wakes) = counted();
        shared.refresh(SystemPreferences::default);
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        assert_eq!(shared.take_change(), None);
    }

    #[test]
    fn the_owners_reading_leaves_no_change_to_report() {
        let (shared, wakes) = counted();
        shared.refresh(|| REDUCED);
        assert_eq!(shared.take_reading(|| REDUCED), REDUCED);
        assert_eq!(shared.take_change(), None, "the owner already holds it");
        // An event that restates what the owner took wakes nothing.
        shared.refresh(|| REDUCED);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_watcher_follows_every_event_and_reads_what_detect_reads() {
        let watcher = Watcher::start();
        let subscriptions = watcher
            ._subscriptions
            .as_ref()
            .expect("WinRT's UI settings exist on every desktop Windows");
        assert!(subscriptions.color_values.is_some());
        assert!(subscriptions.advanced_effects.is_some());
        assert!(subscriptions.animations.is_some());
        assert!(subscriptions.text_scale.is_some());
        assert_eq!(watcher.read(), detect());
        assert_eq!(
            watcher.take_change(),
            None,
            "nothing changed since the read"
        );
    }
}
