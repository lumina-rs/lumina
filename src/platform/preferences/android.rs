//! Android system preference reader backed by `lumina-android-platform`.
//!
//! Reads `Configuration` (`uiMode` night mask and `fontScale`),
//! `Settings.Global.animator_duration_scale` (reduce motion),
//! `Settings.Secure.high_text_contrast_enabled` (high contrast), and
//! Material You `android.R.color.system_accent1_500` on API 31+ in process
//! via JNI, keeping `lumina` `unsafe_code = "forbid"`.

use lumina_android_platform::AndroidPreferences;

use crate::api::{Color, ColorScheme, ContrastPreference, MotionPreference, SystemPreferences};

pub(crate) fn detect() -> SystemPreferences {
    let Some(app) = crate::platform::android::active_android_app() else {
        return SystemPreferences::default();
    };
    from_android_preferences(lumina_android_platform::read_preferences(&app))
}

fn from_android_preferences(prefs: AndroidPreferences) -> SystemPreferences {
    let color_scheme = if prefs.dark_mode {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    };
    let motion = if prefs.reduce_motion {
        MotionPreference::Reduce
    } else {
        MotionPreference::NoPreference
    };
    let contrast = if prefs.high_contrast {
        ContrastPreference::More
    } else {
        ContrastPreference::NoPreference
    };
    let accent_color = prefs.accent_color.map(|[r, g, b, _]| Color::srgb(r, g, b));

    SystemPreferences::new()
        .with_color_scheme(color_scheme)
        .with_motion(motion)
        .with_contrast(contrast)
        .with_text_scale(prefs.text_scale)
        .with_accent_color(accent_color)
}
