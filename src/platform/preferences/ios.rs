//! iOS system preference reader backed by `lumina-ios-platform`.
//!
//! Reads `UITraitCollection` (colour scheme, contrast, Dynamic Type
//! `UIContentSizeCategory`), `UIAccessibility` display flags (reduce motion,
//! reduce transparency, darker system colours), and resolved `tintColor`
//! in process on the main thread, keeping `lumina` `unsafe_code = "forbid"`.

use lumina_ios_platform::{IosColorScheme, IosPreferences};

use crate::api::{
    Color, ColorScheme, ContrastPreference, MotionPreference, SystemPreferences,
    TransparencyPreference,
};

pub(crate) fn detect() -> SystemPreferences {
    from_ios_preferences(lumina_ios_platform::read_preferences(
        None::<&winit::window::Window>,
    ))
}

fn from_ios_preferences(prefs: IosPreferences) -> SystemPreferences {
    let color_scheme = match prefs.color_scheme {
        IosColorScheme::Dark => ColorScheme::Dark,
        IosColorScheme::Light => ColorScheme::Light,
    };
    let motion = if prefs.reduce_motion {
        MotionPreference::Reduce
    } else {
        MotionPreference::NoPreference
    };
    let transparency = if prefs.reduce_transparency {
        TransparencyPreference::Reduce
    } else {
        TransparencyPreference::NoPreference
    };
    let contrast = if prefs.increase_contrast {
        ContrastPreference::More
    } else {
        ContrastPreference::NoPreference
    };
    let accent_color = prefs.tint_color.map(|[r, g, b, _]| Color::srgb(r, g, b));

    SystemPreferences::new()
        .with_color_scheme(color_scheme)
        .with_motion(motion)
        .with_transparency(transparency)
        .with_contrast(contrast)
        .with_text_scale(prefs.text_scale)
        .with_accent_color(accent_color)
}
