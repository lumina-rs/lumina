//! Windows readers for the user's display preferences: the colour scheme and
//! motion from the registry. Transparency and contrast read as their defaults.

use crate::api::{ColorScheme, MotionPreference, SystemPreferences};

pub(crate) fn detect() -> SystemPreferences {
    SystemPreferences {
        color_scheme: color_scheme(),
        motion: motion(),
        ..SystemPreferences::default()
    }
}

fn color_scheme() -> ColorScheme {
    use std::process::Command;

    // Query the registry for AppsUseLightTheme
    // 0 = dark mode, 1 = light mode
    let output = Command::new("reg")
        .args([
            "query",
            r"HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "/v",
            "AppsUseLightTheme",
        ])
        .output();

    match output {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            // Look for "0x0" which indicates dark mode
            if stdout.contains("0x0") {
                ColorScheme::Dark
            } else {
                ColorScheme::Light
            }
        }
        _ => ColorScheme::Light,
    }
}

fn motion() -> MotionPreference {
    use std::process::Command;

    // Query the registry for animation settings
    // When "Turn off all unnecessary animations" is checked in Ease of Access,
    // ClientAreaAnimation is set to 0
    let output = Command::new("reg")
        .args([
            "query",
            r"HKCU\Control Panel\Desktop\WindowMetrics",
            "/v",
            "MinAnimate",
        ])
        .output();

    match output {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            // MinAnimate = 0 means animations are disabled
            if stdout.contains("0x0") {
                MotionPreference::Reduce
            } else {
                MotionPreference::NoPreference
            }
        }
        _ => MotionPreference::NoPreference,
    }
}
