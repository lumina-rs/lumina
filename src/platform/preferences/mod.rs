//! Reads the user's display preferences from the system, and holds the
//! preferences a renderer acts on: the system's latest reading with the app's
//! overrides over it.
//!
//! macOS reads in process from AppKit on every build; the other desktops read
//! with the `desktop` feature, the web through the browser's media queries,
//! whose change events say when to read again. A native build with no reader
//! reports every axis as its default.

#[cfg(target_os = "macos")]
mod macos;

use crate::api::{PreferenceOverrides, SystemPreferences};

/// Whether a reading is cheap enough to take on every frame, which is how a
/// renderer notices a change the platform does not announce. macOS announces
/// one only through an observer API that is `unsafe`, and its reads are
/// in-process lookups of values AppKit keeps current.
pub(crate) const POLLED: bool = cfg!(target_os = "macos");

/// Every axis, as the system reports it now.
pub(crate) fn detect() -> SystemPreferences {
    SystemPreferences {
        color_scheme: color_scheme(),
        motion: motion(),
        transparency: transparency(),
        contrast: contrast(),
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos::{color_scheme, contrast, motion, transparency};

#[cfg(all(
    not(target_os = "macos"),
    not(target_arch = "wasm32"),
    feature = "desktop"
))]
pub(crate) use super::desktop::preferences::{color_scheme, motion};

#[cfg(target_arch = "wasm32")]
pub(crate) use crate::web::preferences::{color_scheme, contrast, motion, transparency};

#[cfg(all(
    not(target_os = "macos"),
    not(target_arch = "wasm32"),
    not(feature = "desktop")
))]
pub(crate) fn color_scheme() -> crate::api::ColorScheme {
    crate::api::ColorScheme::default()
}

#[cfg(all(
    not(target_os = "macos"),
    not(target_arch = "wasm32"),
    not(feature = "desktop")
))]
pub(crate) fn motion() -> crate::api::MotionPreference {
    crate::api::MotionPreference::default()
}

// No native reader outside macOS reports these yet; they read as their
// defaults.
#[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
pub(crate) fn transparency() -> crate::api::TransparencyPreference {
    crate::api::TransparencyPreference::default()
}

#[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
pub(crate) fn contrast() -> crate::api::ContrastPreference {
    crate::api::ContrastPreference::default()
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
