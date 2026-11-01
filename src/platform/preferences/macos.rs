//! macOS readers: the appearance from the user defaults, the accessibility
//! display options from `NSWorkspace`. Each is an in-process lookup of a value
//! AppKit keeps current, cheap enough to take on every frame, which is how a
//! change is noticed: the change notification is observed only through
//! `unsafe` calls, so nothing subscribes to it.

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSUserDefaults};

use crate::api::{
    ColorScheme, ContrastPreference, MotionPreference, SystemPreferences, TransparencyPreference,
};

pub(crate) fn detect() -> SystemPreferences {
    SystemPreferences {
        color_scheme: color_scheme(),
        motion: motion(),
        transparency: transparency(),
        contrast: contrast(),
    }
}

fn color_scheme() -> ColorScheme {
    // "Dark" in dark mode; absent in light mode.
    let style = NSUserDefaults::standardUserDefaults()
        .stringForKey(&NSString::from_str("AppleInterfaceStyle"));
    if style.is_some_and(|style| style.to_string().eq_ignore_ascii_case("dark")) {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    }
}

fn motion() -> MotionPreference {
    if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion() {
        MotionPreference::Reduce
    } else {
        MotionPreference::NoPreference
    }
}

fn transparency() -> TransparencyPreference {
    if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency() {
        TransparencyPreference::Reduce
    } else {
        TransparencyPreference::NoPreference
    }
}

/// macOS offers more contrast, never less.
fn contrast() -> ContrastPreference {
    if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast() {
        ContrastPreference::More
    } else {
        ContrastPreference::NoPreference
    }
}
