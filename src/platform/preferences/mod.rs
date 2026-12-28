//! Reads the user's display preferences from the system, and holds the
//! preferences a renderer acts on: the system's latest reading with the app's
//! overrides over it.
//!
//! macOS reads in process from AppKit, iOS reads in process from UIKit
//! (`UITraitCollection`, `UIAccessibility`, Dynamic Type, and `tintColor` via
//! `lumina-ios-platform`), Android reads in process via JNI (`Configuration`,
//! `Settings.Global`, `Settings.Secure`, and Material You dynamic accent via
//! `lumina-android-platform`), Windows reads from WinRT's UI settings and Linux
//! from the XDG desktop portal, each on every build; the web reads through the
//! browser's media queries. Any other target reports every axis as its default.

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "windows")]
mod winrt;

use std::sync::Arc;

use crate::api::{PreferenceOverrides, SystemPreferences};

/// Called on a reader's own thread when the system announces a change.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

/// Whether a reading is cheap enough to take on every frame, which is how a
/// renderer notices a change the platform does not announce. macOS, iOS, and
/// Android all read in-process from values the OS keeps current.
const POLLED: bool = cfg!(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "android"
));

/// Every axis, as the system reports it now.
pub(crate) fn detect() -> SystemPreferences {
    #[cfg(target_os = "android")]
    {
        android::detect()
    }
    #[cfg(target_os = "ios")]
    {
        ios::detect()
    }
    #[cfg(target_os = "macos")]
    {
        macos::detect()
    }
    #[cfg(target_os = "linux")]
    {
        portal::detect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::preferences::detect()
    }
    #[cfg(target_os = "windows")]
    {
        winrt::detect()
    }
    #[cfg(not(any(
        target_os = "android",
        target_os = "ios",
        target_os = "macos",
        target_os = "linux",
        target_arch = "wasm32",
        target_os = "windows"
    )))]
    {
        SystemPreferences::default()
    }
}

/// Where a renderer's system preferences come from, and how it learns that
/// they changed: on Linux the portal's signal, on Windows the UI settings'
/// change events, on the web the media queries' `change` events, and on
/// macOS, which announces nothing it can observe safely, a reading on every
/// frame and whenever the window is focused or shown.
pub(crate) struct PreferenceSource {
    #[cfg(target_os = "linux")]
    portal: portal::Watcher,
    #[cfg(target_os = "windows")]
    winrt: winrt::Watcher,
    #[cfg(target_arch = "wasm32")]
    web: Option<crate::web::preferences::PreferenceWatcher>,
}

impl PreferenceSource {
    /// Starts reading. The Linux portal answers on a thread of its own, so a
    /// renderer starts it before creating its GPU device and takes the
    /// [`first_reading`](Self::first_reading) after.
    pub(crate) fn start() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            portal: portal::Watcher::start(),
            #[cfg(target_os = "windows")]
            winrt: winrt::Watcher::start(),
            #[cfg(target_arch = "wasm32")]
            web: None,
        }
    }

    /// The system's preferences as a renderer starts. On Linux this waits for
    /// the portal, at most `portal::FIRST_READING_TIMEOUT` after
    /// [`start`](Self::start).
    pub(crate) fn first_reading(&self) -> SystemPreferences {
        #[cfg(target_os = "linux")]
        {
            self.portal.first_reading()
        }
        #[cfg(target_os = "windows")]
        {
            self.winrt.read()
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            detect()
        }
    }

    /// Redraws `window` when the system announces a change, so a window that
    /// is not drawing draws again and takes it.
    pub(crate) fn watch(&mut self, window: &Arc<winit::window::Window>) {
        #[cfg(target_os = "linux")]
        {
            let window = Arc::clone(window);
            self.portal
                .set_wake(Arc::new(move || window.request_redraw()));
        }
        #[cfg(target_os = "windows")]
        {
            let window = Arc::clone(window);
            self.winrt
                .set_wake(Arc::new(move || window.request_redraw()));
        }
        #[cfg(target_arch = "wasm32")]
        {
            let window = Arc::clone(window);
            self.web = crate::web::preferences::PreferenceWatcher::new(move || {
                window.request_redraw();
            });
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_arch = "wasm32")))]
        let _ = window;
    }

    /// Stops waking the previous window on preference changes, dropping its
    /// reference so the OS window can be destroyed across suspend/resume.
    pub(crate) fn unwatch(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.portal.clear_wake();
        }
        #[cfg(target_os = "windows")]
        {
            self.winrt.clear_wake();
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.web = None;
        }
    }

    /// A reading, at the start of a frame, if the system's preferences may
    /// have changed since the last: once the portal, a UI settings event or a
    /// media query has announced a change, and on macOS every frame.
    pub(crate) fn changed_reading(&self) -> Option<SystemPreferences> {
        #[cfg(target_os = "linux")]
        {
            self.portal.take_change()
        }
        #[cfg(target_os = "windows")]
        {
            self.winrt.take_change()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.web
                .as_ref()
                .is_some_and(crate::web::preferences::PreferenceWatcher::take_change)
                .then(detect)
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_arch = "wasm32")))]
        {
            POLLED.then(detect)
        }
    }

    /// A reading when the window is focused or shown, where a change made
    /// away from it shows only then (macOS).
    pub(crate) fn reading_on_shown(&self) -> Option<SystemPreferences> {
        POLLED.then(detect)
    }

    /// The reading once winit reports that the window's theme changed:
    /// `last` with winit's colour scheme, or a whole reading where the
    /// system's own reader holds the scheme. On macOS the theme event is when
    /// an appearance change shows; on Windows winit's scheme is not the UI
    /// settings' (winit reads light under every contrast theme), and the
    /// scheme has one source.
    pub(crate) fn reading_on_theme(
        &self,
        theme: winit::window::Theme,
        last: SystemPreferences,
    ) -> SystemPreferences {
        #[cfg(target_os = "windows")]
        {
            let _ = (theme, last);
            self.winrt.read()
        }
        #[cfg(not(target_os = "windows"))]
        {
            if POLLED {
                detect()
            } else {
                SystemPreferences {
                    color_scheme: crate::api::ColorScheme::from_winit(theme),
                    ..last
                }
            }
        }
    }
}

/// The preferences a renderer acts on: the system's latest reading, with the
/// app's overrides over it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct PreferenceState {
    system: SystemPreferences,
    overrides: PreferenceOverrides,
}

impl PreferenceState {
    /// The state of a renderer that has read `system` and has no overrides.
    pub(crate) fn new(system: SystemPreferences) -> Self {
        Self {
            system: system.sanitized(),
            overrides: PreferenceOverrides::default(),
        }
    }

    /// The system's preferences with the overrides applied: what the
    /// renderer acts on.
    pub(crate) fn effective(&self) -> SystemPreferences {
        self.system.with_overrides(self.overrides)
    }

    /// The system's preferences as last read.
    pub(crate) fn system(&self) -> SystemPreferences {
        self.system
    }

    pub(crate) fn overrides(&self) -> PreferenceOverrides {
        self.overrides
    }

    /// Takes `reading` as the system's preferences. Returns whether the
    /// effective preferences changed: a change on an overridden axis does not
    /// reach them.
    pub(crate) fn observe(&mut self, reading: SystemPreferences) -> bool {
        let before = self.effective();
        self.system = reading.sanitized();
        self.effective() != before
    }

    /// Sets the app's overrides. Returns whether the effective preferences
    /// changed.
    pub(crate) fn set_overrides(&mut self, overrides: PreferenceOverrides) -> bool {
        let before = self.effective();
        self.overrides = overrides.sanitized();
        self.effective() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, ColorScheme, MotionPreference, TransparencyPreference};

    const REDUCED: SystemPreferences = SystemPreferences::new()
        .with_color_scheme(ColorScheme::Light)
        .with_motion(MotionPreference::Reduce)
        .with_transparency(TransparencyPreference::Reduce);

    #[test]
    fn the_same_reading_changes_nothing() {
        let mut state = PreferenceState::new(REDUCED);
        assert!(!state.observe(REDUCED));
        assert_eq!(state.effective(), REDUCED);
    }

    #[test]
    fn a_new_reading_changes_the_effective_preferences() {
        let mut state = PreferenceState::new(SystemPreferences::default());
        assert!(state.observe(REDUCED));
        assert_eq!(state.effective(), REDUCED);
        assert_eq!(state.system(), REDUCED);
    }

    #[test]
    fn a_change_on_an_overridden_axis_is_kept_but_not_acted_on() {
        let mut state = PreferenceState::new(SystemPreferences::default());
        let overrides = PreferenceOverrides::new()
            .with_motion(MotionPreference::NoPreference)
            .with_transparency(TransparencyPreference::NoPreference);
        assert!(!state.set_overrides(overrides), "they restate the system");
        assert!(!state.observe(REDUCED), "both changed axes are overridden");
        assert_eq!(state.system(), REDUCED);
        assert!(
            state.set_overrides(PreferenceOverrides::default()),
            "lifting the overrides reveals the system's reading"
        );
        assert_eq!(state.effective(), REDUCED);
    }

    #[test]
    fn non_finite_readings_are_sanitized_and_never_trigger_spurious_changes() {
        let mut state = PreferenceState::new(SystemPreferences::default());
        let mut bad = SystemPreferences::new();
        bad.text_scale = f32::NAN;
        bad.accent_color = Some(Color::linear(f32::NAN, 0.2, 0.3, 1.0));
        assert!(!state.observe(bad));
        assert!(!state.observe(bad));
        assert_eq!(state.effective(), SystemPreferences::default());
    }
}
