//! Reads the user's display preferences from the system, and holds the
//! preferences a renderer acts on: the system's latest reading with the app's
//! overrides over it.
//!
//! macOS reads in process from AppKit and Linux from the XDG desktop portal,
//! both on every build; Windows reads with the `desktop` feature, the web
//! through the browser's media queries. A native build with no reader reports
//! every axis as its default.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod portal;

use std::sync::Arc;

use crate::api::{ColorScheme, PreferenceOverrides, SystemPreferences};

/// Whether a reading is cheap enough to take on every frame, which is how a
/// renderer notices a change the platform does not announce. macOS announces
/// one only through an observer API that is `unsafe`, and its reads are
/// in-process lookups of values AppKit keeps current.
const POLLED: bool = cfg!(target_os = "macos");

/// Every axis, as the system reports it now.
pub(crate) fn detect() -> SystemPreferences {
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
    #[cfg(all(target_os = "windows", feature = "desktop"))]
    {
        super::desktop::preferences::detect()
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "linux",
        target_arch = "wasm32",
        all(target_os = "windows", feature = "desktop")
    )))]
    {
        SystemPreferences::default()
    }
}

/// Where a renderer's system preferences come from, and how it learns that
/// they changed: on Linux the portal's signal, on the web the media queries'
/// `change` events, on Windows winit's theme event, and on macOS, which
/// announces nothing it can observe safely, a reading on every frame and
/// whenever the window is focused or shown.
pub(crate) struct PreferenceSource {
    #[cfg(target_os = "linux")]
    portal: portal::Watcher,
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
        #[cfg(not(target_os = "linux"))]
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
        #[cfg(target_arch = "wasm32")]
        {
            let window = Arc::clone(window);
            self.web = crate::web::preferences::PreferenceWatcher::new(move || {
                window.request_redraw();
            });
        }
        #[cfg(not(any(target_os = "linux", target_arch = "wasm32")))]
        let _ = window;
    }

    /// A reading, at the start of a frame, if the system's preferences may
    /// have changed since the last: once the portal or a media query has
    /// announced a change, and on macOS every frame.
    pub(crate) fn changed_reading(&self) -> Option<SystemPreferences> {
        #[cfg(target_os = "linux")]
        {
            self.portal.take_change()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.web
                .as_ref()
                .is_some_and(crate::web::preferences::PreferenceWatcher::take_change)
                .then(detect)
        }
        #[cfg(not(any(target_os = "linux", target_arch = "wasm32")))]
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
    /// `last` with winit's colour scheme, or on macOS a whole reading, since
    /// the theme event is when an appearance change shows.
    pub(crate) fn reading_on_theme(
        &self,
        theme: winit::window::Theme,
        last: SystemPreferences,
    ) -> SystemPreferences {
        if POLLED {
            detect()
        } else {
            SystemPreferences {
                color_scheme: ColorScheme::from_winit(theme),
                ..last
            }
        }
    }
}

/// The preferences a renderer acts on: the system's latest reading, with the
/// app's overrides over it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PreferenceState {
    system: SystemPreferences,
    overrides: PreferenceOverrides,
}

impl PreferenceState {
    /// The state of a renderer that has read `system` and has no overrides.
    pub(crate) fn new(system: SystemPreferences) -> Self {
        Self {
            system,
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
        self.system = reading;
        self.effective() != before
    }

    /// Sets the app's overrides. Returns whether the effective preferences
    /// changed.
    pub(crate) fn set_overrides(&mut self, overrides: PreferenceOverrides) -> bool {
        let before = self.effective();
        self.overrides = overrides;
        self.effective() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ColorScheme, ContrastPreference, MotionPreference, TransparencyPreference};

    const REDUCED: SystemPreferences = SystemPreferences {
        color_scheme: ColorScheme::Light,
        motion: MotionPreference::Reduce,
        transparency: TransparencyPreference::Reduce,
        contrast: ContrastPreference::NoPreference,
    };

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
        let overrides = PreferenceOverrides {
            motion: Some(MotionPreference::NoPreference),
            transparency: Some(TransparencyPreference::NoPreference),
            ..PreferenceOverrides::default()
        };
        assert!(!state.set_overrides(overrides), "they restate the system");
        assert!(!state.observe(REDUCED), "both changed axes are overridden");
        assert_eq!(state.system(), REDUCED);
        assert!(
            state.set_overrides(PreferenceOverrides::default()),
            "lifting the overrides reveals the system's reading"
        );
        assert_eq!(state.effective(), REDUCED);
    }
}
