//! Reads the user's display preferences from the system: the desktop readers
//! with the `desktop` feature, the browser's media queries on the web. A
//! native build without `desktop` has no reader, and every axis reads as its
//! default.

use crate::api::{ContrastPreference, SystemPreferences, TransparencyPreference};

/// Every axis, as the system reports it now.
pub(crate) fn detect() -> SystemPreferences {
    SystemPreferences {
        color_scheme: color_scheme(),
        motion: motion(),
        transparency: transparency(),
        contrast: contrast(),
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
pub(crate) use super::desktop::preferences::{color_scheme, motion};

#[cfg(target_arch = "wasm32")]
pub(crate) use crate::web::preferences::{color_scheme, motion};

#[cfg(all(not(target_arch = "wasm32"), not(feature = "desktop")))]
pub(crate) fn color_scheme() -> crate::api::ColorScheme {
    crate::api::ColorScheme::default()
}

#[cfg(all(not(target_arch = "wasm32"), not(feature = "desktop")))]
pub(crate) fn motion() -> crate::api::MotionPreference {
    crate::api::MotionPreference::default()
}

// No platform reader reports these yet; they read as their defaults.
pub(crate) fn transparency() -> TransparencyPreference {
    TransparencyPreference::default()
}

pub(crate) fn contrast() -> ContrastPreference {
    ContrastPreference::default()
}
