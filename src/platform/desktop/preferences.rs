//! Desktop readers for the user's display preferences, one function per axis
//! and operating system. [`crate::platform::preferences`] chooses among them.

use crate::api::{ColorScheme, MotionPreference};

// --- macOS implementation ---
#[cfg(target_os = "macos")]
pub(crate) fn color_scheme() -> ColorScheme {
    use std::process::Command;

    // Query AppleInterfaceStyle from user defaults
    // Returns "Dark" if dark mode, empty/error if light mode
    let output = Command::new("defaults")
        .args(["read", "-g", "AppleInterfaceStyle"])
        .output();

    match output {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if stdout.trim().eq_ignore_ascii_case("dark") {
                ColorScheme::Dark
            } else {
                ColorScheme::Light
            }
        }
        _ => ColorScheme::Light, // Default to light if not set or error
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn motion() -> MotionPreference {
    use std::process::Command;

    // Query reduceMotion from accessibility preferences
    let output = Command::new("defaults")
        .args(["read", "com.apple.universalaccess", "reduceMotion"])
        .output();

    match output {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if stdout.trim() == "1" {
                MotionPreference::Reduce
            } else {
                MotionPreference::NoPreference
            }
        }
        _ => MotionPreference::NoPreference,
    }
}

// --- Windows implementation ---
#[cfg(target_os = "windows")]
pub(crate) fn color_scheme() -> ColorScheme {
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

#[cfg(target_os = "windows")]
pub(crate) fn motion() -> MotionPreference {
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

// --- Linux implementation ---
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
pub(crate) fn color_scheme() -> ColorScheme {
    use std::process::Command;

    // Try XDG Desktop Portal first (works in Flatpak and modern desktops)
    // The portal returns: 0 = no preference, 1 = dark, 2 = light
    let portal_result = Command::new("busctl")
        .args([
            "--user",
            "call",
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
            "Read",
            "ss",
            "org.freedesktop.appearance",
            "color-scheme",
        ])
        .output();

    if let Ok(output) = portal_result
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        // Portal returns variant containing uint32 value
        // 1 = prefer dark, 2 = prefer light, 0 = no preference
        if stdout.contains("1") && !stdout.contains("2") {
            return ColorScheme::Dark;
        }
    }

    // Fallback: Check GTK theme name for "dark" suffix
    let gtk_result = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "gtk-theme"])
        .output();

    if let Ok(output) = gtk_result
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout).to_lowercase();
        if stdout.contains("dark") {
            return ColorScheme::Dark;
        }
    }

    ColorScheme::Light
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
pub(crate) fn motion() -> MotionPreference {
    use std::process::Command;

    // Try XDG Desktop Portal for reduce-motion preference (if available)
    // Note: This is a newer portal interface, may not be widely supported yet
    let portal_result = Command::new("busctl")
        .args([
            "--user",
            "call",
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
            "Read",
            "ss",
            "org.gnome.desktop.interface",
            "enable-animations",
        ])
        .output();

    if let Ok(output) = portal_result
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        // If animations are disabled (false), user prefers reduced motion
        if stdout.contains("false") {
            return MotionPreference::Reduce;
        }
    }

    // Fallback: Check GTK enable-animations setting
    let gtk_result = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .output();

    if let Ok(output) = gtk_result
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.trim() == "false" {
            return MotionPreference::Reduce;
        }
    }

    MotionPreference::NoPreference
}

// --- FreeBSD/OpenBSD/NetBSD implementation ---
#[cfg(any(
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
pub(crate) fn color_scheme() -> ColorScheme {
    // BSD systems typically use similar desktop environments as Linux
    // For now, default to light mode
    // TODO: Implement XDG portal detection similar to Linux
    ColorScheme::Light
}

#[cfg(any(
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
pub(crate) fn motion() -> MotionPreference {
    MotionPreference::NoPreference
}

// --- Fallback for other platforms ---
#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    target_arch = "wasm32"
)))]
pub(crate) fn color_scheme() -> ColorScheme {
    ColorScheme::Light
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    target_arch = "wasm32"
)))]
pub(crate) fn motion() -> MotionPreference {
    MotionPreference::NoPreference
}
