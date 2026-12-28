//! macOS readers: the appearance from user defaults, the accessibility
//! display options from `NSWorkspace`, and the accent colour from
//! `NSColor::controlAccentColor`. Each is an in-process lookup of a value
//! AppKit keeps current, cheap enough to take on every frame, which is how a
//! change is noticed: the change notification is observed only through
//! `unsafe` calls, so nothing subscribes to it.
//!
//! macOS desktop AppKit does not expose a Dynamic Type text multiplier
//! (desktop scaling uses display backing scale, already reported by `winit`),
//! so `text_scale` always reads as `1.0`.

use objc2_app_kit::{NSColor, NSColorSpace, NSWorkspace};
use objc2_foundation::{NSString, NSUserDefaults};

use crate::api::{
    Color, ColorScheme, ContrastPreference, MotionPreference, SystemPreferences,
    TransparencyPreference,
};

pub(crate) fn detect() -> SystemPreferences {
    SystemPreferences::new()
        .with_color_scheme(color_scheme())
        .with_motion(motion())
        .with_transparency(transparency())
        .with_contrast(contrast())
        .with_accent_color(accent_color())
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

fn accent_color() -> Option<Color> {
    let accent = NSColor::controlAccentColor();
    let srgb = accent.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    let r = srgb.redComponent() as f32;
    let g = srgb.greenComponent() as f32;
    let b = srgb.blueComponent() as f32;
    if !(r.is_finite() && g.is_finite() && b.is_finite()) {
        return None;
    }
    Some(Color::srgb(
        r.clamp(0.0, 1.0),
        g.clamp(0.0, 1.0),
        b.clamp(0.0, 1.0),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_detect_reports_valid_accent_and_unit_text_scale() {
        let prefs = detect();
        assert_eq!(prefs.text_scale, 1.0);
        let accent = prefs
            .accent_color
            .expect("macOS controlAccentColor resolves into sRGB");
        for channel in [
            accent.linear_r(),
            accent.linear_g(),
            accent.linear_b(),
            accent.alpha(),
        ] {
            assert!(
                channel.is_finite() && (0.0..=1.0).contains(&channel),
                "unexpected linear channel value {channel} in {accent:?}"
            );
        }
        assert_eq!(accent.alpha(), 1.0);
    }
}
