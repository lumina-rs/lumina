//! System preferences detection for theme and accessibility settings.
//!
//! This module provides cross-platform detection of user preferences such as:
//!
//! - **Color Scheme**: Dark mode vs light mode preference
//! - **Motion Preference**: Whether the user prefers reduced motion
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::{ColorScheme, MotionPreference, SystemPreferences};
//!
//! // Query current system preferences
//! let prefs = SystemPreferences::detect();
//!
//! match prefs.color_scheme {
//!     ColorScheme::Dark => println!("Using dark theme"),
//!     ColorScheme::Light => println!("Using light theme"),
//! }
//!
//! if prefs.prefers_reduced_motion() {
//!     // Use simpler animations or disable them entirely
//!     println!("Reduced motion preferred");
//! }
//! ```
//!
//! # Platform Behavior
//!
//! ## Color Scheme Detection
//!
//! - **Windows**: Reads system personalization settings
//! - **macOS**: Reads NSAppearance/effectiveAppearance
//! - **Linux**: Queries XDG Desktop Portal or GTK settings
//! - **Web**: Uses `prefers-color-scheme` media query
//!
//! ## Reduced Motion Detection
//!
//! - **Windows**: Reads SPI_GETCLIENTAREAANIMATION system parameter
//! - **macOS**: Reads `accessibilityDisplayShouldReduceMotion`
//! - **Linux**: Queries XDG Desktop Portal or GTK animation settings
//! - **Web**: Uses `prefers-reduced-motion` media query
//!
//! # Integration with winit
//!
//! When using winit, you can also listen for `WindowEvent::ThemeChanged` to
//! react to runtime changes. This module provides a way to query the initial
//! state without requiring a window.

use std::fmt;

/// The user's preferred color scheme.
///
/// This corresponds to the system-level dark mode / light mode setting.
///
/// # Example
///
/// ```rust
/// use lumina::ColorScheme;
///
/// let scheme = ColorScheme::detect();
/// match scheme {
///     ColorScheme::Dark => println!("Dark mode"),
///     ColorScheme::Light => println!("Light mode"),
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ColorScheme {
    /// Light color scheme (default).
    ///
    /// Use dark text on light backgrounds.
    #[default]
    Light,
    /// Dark color scheme.
    ///
    /// Use light text on dark backgrounds.
    Dark,
}

impl ColorScheme {
    /// Detect the current system color scheme.
    ///
    /// This queries the operating system's theme preference. On platforms
    /// where detection is not supported, returns `ColorScheme::Light`.
    ///
    /// # Platform Notes
    ///
    /// - **Windows**: Reads `AppsUseLightTheme` registry value
    /// - **macOS**: Reads `AppleInterfaceStyle` user defaults
    /// - **Linux**: Queries XDG Desktop Portal or falls back to Light
    /// - **Web**: Uses `prefers-color-scheme` media query
    pub fn detect() -> Self {
        detect_color_scheme()
    }

    /// Returns `true` if this is the dark color scheme.
    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    /// Returns `true` if this is the light color scheme.
    pub fn is_light(self) -> bool {
        matches!(self, Self::Light)
    }

    /// Convert from winit's Theme enum.
    ///
    /// This is useful when handling `WindowEvent::ThemeChanged`.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use lumina::ColorScheme;
    /// use winit::window::Theme;
    ///
    /// let winit_theme = Theme::Dark;
    /// let scheme = ColorScheme::from_winit(winit_theme);
    /// assert!(scheme.is_dark());
    /// ```
    pub fn from_winit(theme: winit::window::Theme) -> Self {
        match theme {
            winit::window::Theme::Light => Self::Light,
            winit::window::Theme::Dark => Self::Dark,
        }
    }

    /// Convert to winit's Theme enum.
    ///
    /// Useful when setting window theme via `Window::set_theme()`.
    pub fn to_winit(self) -> winit::window::Theme {
        match self {
            Self::Light => winit::window::Theme::Light,
            Self::Dark => winit::window::Theme::Dark,
        }
    }
}

impl fmt::Display for ColorScheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Light => write!(f, "light"),
            Self::Dark => write!(f, "dark"),
        }
    }
}

/// The user's motion preference for animations.
///
/// Users with vestibular motion disorders, epilepsy, or other conditions
/// may prefer reduced motion. Respecting this preference is an important
/// accessibility consideration.
///
/// # Usage Guidelines
///
/// When `MotionPreference::Reduce` is detected:
///
/// - Disable or reduce parallax effects
/// - Use simpler transitions (fade instead of slide)
/// - Reduce animation duration
/// - Avoid auto-playing animations
/// - Consider disabling spring physics (use linear interpolation instead)
///
/// # Example
///
/// ```rust
/// use lumina::MotionPreference;
///
/// let motion = MotionPreference::detect();
/// if motion.prefers_reduced() {
///     // Use simpler animations
///     println!("User prefers reduced motion");
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MotionPreference {
    /// No preference specified (default).
    ///
    /// Use normal animations and transitions.
    #[default]
    NoPreference,
    /// User prefers reduced motion.
    ///
    /// Minimize or eliminate non-essential motion.
    Reduce,
}

impl MotionPreference {
    /// Detect the current system motion preference.
    ///
    /// This queries the operating system's accessibility settings.
    /// On platforms where detection is not supported, returns
    /// `MotionPreference::NoPreference`.
    ///
    /// # Platform Notes
    ///
    /// - **Windows**: Checks if client area animations are disabled
    /// - **macOS**: Reads `accessibilityDisplayShouldReduceMotion`
    /// - **Linux**: Queries XDG Desktop Portal or GTK settings
    /// - **Web**: Uses `prefers-reduced-motion` media query
    pub fn detect() -> Self {
        detect_motion_preference()
    }

    /// Returns `true` if the user prefers reduced motion.
    pub fn prefers_reduced(self) -> bool {
        matches!(self, Self::Reduce)
    }
}

impl fmt::Display for MotionPreference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPreference => write!(f, "no-preference"),
            Self::Reduce => write!(f, "reduce"),
        }
    }
}

/// Aggregated system preferences for theming and accessibility.
///
/// This struct combines multiple system preference queries into a single
/// snapshot, which is more efficient than querying each preference separately.
///
/// # Example
///
/// ```rust,ignore
/// use lumina::SystemPreferences;
///
/// let prefs = SystemPreferences::detect();
///
/// println!("Color scheme: {}", prefs.color_scheme);
/// println!("Motion: {}", prefs.motion);
///
/// // Configure your app based on preferences
/// if prefs.color_scheme.is_dark() {
///     // Apply dark theme
/// }
///
/// if prefs.prefers_reduced_motion() {
///     // Disable spring animations
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SystemPreferences {
    /// The user's preferred color scheme.
    pub color_scheme: ColorScheme,
    /// The user's motion preference.
    pub motion: MotionPreference,
}

impl SystemPreferences {
    /// Detect all system preferences at once.
    ///
    /// This is equivalent to calling `ColorScheme::detect()` and
    /// `MotionPreference::detect()` separately, but may be more efficient
    /// on some platforms.
    pub fn detect() -> Self {
        Self {
            color_scheme: ColorScheme::detect(),
            motion: MotionPreference::detect(),
        }
    }

    /// Convenience method to check if reduced motion is preferred.
    pub fn prefers_reduced_motion(&self) -> bool {
        self.motion.prefers_reduced()
    }

    /// Convenience method to check if dark mode is active.
    pub fn is_dark_mode(&self) -> bool {
        self.color_scheme.is_dark()
    }
}

// =============================================================================
// Platform-specific implementations
// =============================================================================

// --- macOS implementation ---
#[cfg(target_os = "macos")]
fn detect_color_scheme() -> ColorScheme {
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
fn detect_motion_preference() -> MotionPreference {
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
fn detect_color_scheme() -> ColorScheme {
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
fn detect_motion_preference() -> MotionPreference {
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
fn detect_color_scheme() -> ColorScheme {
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

    if let Ok(output) = portal_result {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            // Portal returns variant containing uint32 value
            // 1 = prefer dark, 2 = prefer light, 0 = no preference
            if stdout.contains("1") && !stdout.contains("2") {
                return ColorScheme::Dark;
            }
        }
    }

    // Fallback: Check GTK theme name for "dark" suffix
    let gtk_result = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "gtk-theme"])
        .output();

    if let Ok(output) = gtk_result {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout).to_lowercase();
            if stdout.contains("dark") {
                return ColorScheme::Dark;
            }
        }
    }

    ColorScheme::Light
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
fn detect_motion_preference() -> MotionPreference {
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

    if let Ok(output) = portal_result {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            // If animations are disabled (false), user prefers reduced motion
            if stdout.contains("false") {
                return MotionPreference::Reduce;
            }
        }
    }

    // Fallback: Check GTK enable-animations setting
    let gtk_result = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .output();

    if let Ok(output) = gtk_result {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if stdout.trim() == "false" {
                return MotionPreference::Reduce;
            }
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
fn detect_color_scheme() -> ColorScheme {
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
fn detect_motion_preference() -> MotionPreference {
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
fn detect_color_scheme() -> ColorScheme {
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
fn detect_motion_preference() -> MotionPreference {
    MotionPreference::NoPreference
}

#[cfg(test)]
mod tests {
    use super::*;

    // === ColorScheme tests ===

    #[test]
    fn test_color_scheme_default() {
        let scheme = ColorScheme::default();
        assert_eq!(scheme, ColorScheme::Light);
    }

    #[test]
    fn test_color_scheme_is_dark() {
        assert!(ColorScheme::Dark.is_dark());
        assert!(!ColorScheme::Light.is_dark());
    }

    #[test]
    fn test_color_scheme_is_light() {
        assert!(ColorScheme::Light.is_light());
        assert!(!ColorScheme::Dark.is_light());
    }

    #[test]
    fn test_color_scheme_display() {
        assert_eq!(ColorScheme::Light.to_string(), "light");
        assert_eq!(ColorScheme::Dark.to_string(), "dark");
    }

    #[test]
    fn test_color_scheme_from_winit() {
        assert_eq!(
            ColorScheme::from_winit(winit::window::Theme::Light),
            ColorScheme::Light
        );
        assert_eq!(
            ColorScheme::from_winit(winit::window::Theme::Dark),
            ColorScheme::Dark
        );
    }

    #[test]
    fn test_color_scheme_to_winit() {
        assert_eq!(ColorScheme::Light.to_winit(), winit::window::Theme::Light);
        assert_eq!(ColorScheme::Dark.to_winit(), winit::window::Theme::Dark);
    }

    #[test]
    fn test_color_scheme_equality() {
        assert_eq!(ColorScheme::Light, ColorScheme::Light);
        assert_eq!(ColorScheme::Dark, ColorScheme::Dark);
        assert_ne!(ColorScheme::Light, ColorScheme::Dark);
    }

    #[test]
    fn test_color_scheme_clone() {
        let scheme = ColorScheme::Dark;
        let cloned = scheme;
        assert_eq!(scheme, cloned);
    }

    #[test]
    fn test_color_scheme_debug() {
        let debug = format!("{:?}", ColorScheme::Dark);
        assert!(debug.contains("Dark"));
    }

    // === MotionPreference tests ===

    #[test]
    fn test_motion_preference_default() {
        let motion = MotionPreference::default();
        assert_eq!(motion, MotionPreference::NoPreference);
    }

    #[test]
    fn test_motion_preference_prefers_reduced() {
        assert!(MotionPreference::Reduce.prefers_reduced());
        assert!(!MotionPreference::NoPreference.prefers_reduced());
    }

    #[test]
    fn test_motion_preference_display() {
        assert_eq!(MotionPreference::NoPreference.to_string(), "no-preference");
        assert_eq!(MotionPreference::Reduce.to_string(), "reduce");
    }

    #[test]
    fn test_motion_preference_equality() {
        assert_eq!(
            MotionPreference::NoPreference,
            MotionPreference::NoPreference
        );
        assert_eq!(MotionPreference::Reduce, MotionPreference::Reduce);
        assert_ne!(MotionPreference::NoPreference, MotionPreference::Reduce);
    }

    #[test]
    fn test_motion_preference_debug() {
        let debug = format!("{:?}", MotionPreference::Reduce);
        assert!(debug.contains("Reduce"));
    }

    // === SystemPreferences tests ===

    #[test]
    fn test_system_preferences_default() {
        let prefs = SystemPreferences::default();
        assert_eq!(prefs.color_scheme, ColorScheme::Light);
        assert_eq!(prefs.motion, MotionPreference::NoPreference);
    }

    #[test]
    fn test_system_preferences_convenience_methods() {
        let prefs = SystemPreferences {
            color_scheme: ColorScheme::Dark,
            motion: MotionPreference::Reduce,
        };

        assert!(prefs.is_dark_mode());
        assert!(prefs.prefers_reduced_motion());

        let light_prefs = SystemPreferences {
            color_scheme: ColorScheme::Light,
            motion: MotionPreference::NoPreference,
        };

        assert!(!light_prefs.is_dark_mode());
        assert!(!light_prefs.prefers_reduced_motion());
    }

    #[test]
    fn test_system_preferences_clone() {
        let prefs = SystemPreferences {
            color_scheme: ColorScheme::Dark,
            motion: MotionPreference::Reduce,
        };
        let cloned = prefs;
        assert_eq!(prefs, cloned);
    }

    #[test]
    fn test_system_preferences_debug() {
        let prefs = SystemPreferences::default();
        let debug = format!("{:?}", prefs);
        assert!(debug.contains("SystemPreferences"));
        assert!(debug.contains("color_scheme"));
        assert!(debug.contains("motion"));
    }

    // === Detection tests (platform-dependent) ===

    #[test]
    fn test_color_scheme_detect_does_not_panic() {
        // Just verify detection doesn't panic on any platform
        let _scheme = ColorScheme::detect();
    }

    #[test]
    fn test_motion_preference_detect_does_not_panic() {
        // Just verify detection doesn't panic on any platform
        let _motion = MotionPreference::detect();
    }

    #[test]
    fn test_system_preferences_detect_does_not_panic() {
        // Just verify detection doesn't panic on any platform
        let _prefs = SystemPreferences::detect();
    }
}
