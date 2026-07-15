//! Web-specific system preferences detection.
//!
//! This module provides browser-based detection of user preferences using
//! CSS media queries:
//!
//! - `prefers-color-scheme` for dark/light mode
//! - `prefers-reduced-motion` for motion accessibility
//!
//! # Example
//!
//! ```javascript
//! import { WebPreferences, ColorScheme, MotionPreference } from 'lumina-wasm';
//!
//! const prefs = WebPreferences.detect();
//!
//! if (prefs.is_dark_mode()) {
//!     // Apply dark theme
//! }
//!
//! if (prefs.prefers_reduced_motion()) {
//!     // Disable animations
//! }
//! ```

use wasm_bindgen::prelude::*;

/// The user's preferred color scheme (web).
///
/// Detected via the `prefers-color-scheme` CSS media query.
#[wasm_bindgen(js_name = WebColorScheme)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ColorScheme {
    /// Light color scheme (default).
    #[default]
    Light = 0,
    /// Dark color scheme.
    Dark = 1,
}

// wasm-bindgen exports the enum's variants but cannot export methods on a
// C-style enum, so this impl is Rust-only (JS uses WebPreferences).
impl ColorScheme {
    /// Detect the current browser color scheme preference.
    ///
    /// Uses the `prefers-color-scheme` media query.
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
}

/// The user's motion preference (web).
///
/// Detected via the `prefers-reduced-motion` CSS media query.
#[wasm_bindgen(js_name = WebMotionPreference)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MotionPreference {
    /// No preference specified (default).
    #[default]
    NoPreference = 0,
    /// User prefers reduced motion.
    Reduce = 1,
}

// Rust-only for the same reason as ColorScheme's impl above.
impl MotionPreference {
    /// Detect the current browser motion preference.
    ///
    /// Uses the `prefers-reduced-motion` media query.
    pub fn detect() -> Self {
        detect_motion_preference()
    }

    /// Returns `true` if the user prefers reduced motion.
    pub fn prefers_reduced(self) -> bool {
        matches!(self, Self::Reduce)
    }
}

impl crate::api::MotionPreference {
    /// Detect the current browser motion preference.
    ///
    /// Uses the `prefers-reduced-motion` media query. This is the wasm
    /// counterpart of the desktop-feature `detect()`, so
    /// `lumina::MotionPreference::detect()` works on every platform.
    pub fn detect() -> Self {
        match detect_motion_preference() {
            MotionPreference::Reduce => Self::Reduce,
            MotionPreference::NoPreference => Self::NoPreference,
        }
    }
}

/// Aggregated system preferences for web applications.
///
/// Combines color scheme and motion preference queries.
#[wasm_bindgen]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct WebPreferences {
    color_scheme: ColorScheme,
    motion: MotionPreference,
}

#[wasm_bindgen]
impl WebPreferences {
    /// Detect all system preferences at once.
    #[wasm_bindgen]
    pub fn detect() -> Self {
        Self {
            color_scheme: ColorScheme::detect(),
            motion: MotionPreference::detect(),
        }
    }

    /// Get the color scheme preference.
    #[wasm_bindgen(getter, js_name = colorScheme)]
    pub fn color_scheme(&self) -> ColorScheme {
        self.color_scheme
    }

    /// Get the motion preference.
    #[wasm_bindgen(getter)]
    pub fn motion(&self) -> MotionPreference {
        self.motion
    }

    /// Convenience method to check if reduced motion is preferred.
    #[wasm_bindgen(js_name = prefersReducedMotion)]
    pub fn prefers_reduced_motion(&self) -> bool {
        self.motion.prefers_reduced()
    }

    /// Convenience method to check if dark mode is active.
    #[wasm_bindgen(js_name = isDarkMode)]
    pub fn is_dark_mode(&self) -> bool {
        self.color_scheme.is_dark()
    }
}

// =============================================================================
// Detection implementation
// =============================================================================

fn detect_color_scheme() -> ColorScheme {
    if let Some(window) = web_sys::window() {
        if let Ok(Some(mq)) = window.match_media("(prefers-color-scheme: dark)") {
            if mq.matches() {
                return ColorScheme::Dark;
            }
        }
    }
    ColorScheme::Light
}

fn detect_motion_preference() -> MotionPreference {
    if let Some(window) = web_sys::window() {
        if let Ok(Some(mq)) = window.match_media("(prefers-reduced-motion: reduce)") {
            if mq.matches() {
                return MotionPreference::Reduce;
            }
        }
    }
    MotionPreference::NoPreference
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_color_scheme_default() {
        let scheme = ColorScheme::default();
        assert_eq!(scheme, ColorScheme::Light);
    }

    #[test]
    fn test_motion_preference_default() {
        let motion = MotionPreference::default();
        assert_eq!(motion, MotionPreference::NoPreference);
    }

    #[test]
    fn test_web_preferences_default() {
        let prefs = WebPreferences::default();
        assert_eq!(prefs.color_scheme, ColorScheme::Light);
        assert_eq!(prefs.motion, MotionPreference::NoPreference);
    }
}
