//! The user's display preferences: colour scheme, motion, transparency and
//! contrast, CSS's user-preference media features axis for axis.
//!
//! [`SystemPreferences::detect`] reads them from the operating system or the
//! browser. A [`Renderer`](crate::Renderer) holds the effective preferences,
//! the system's with any [`PreferenceOverrides`] applied over them, and acts
//! on them: every tree it lays out takes its motion preference, and every
//! backdrop it draws follows its transparency preference. A headless context
//! takes its preferences from its configuration and never reads the machine
//! it runs on, so a test renders the same everywhere.

use std::fmt;

/// The user's preferred colour scheme: CSS `prefers-color-scheme`.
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
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ColorScheme {
    /// Dark text on light backgrounds (default).
    #[default]
    Light,
    /// Light text on dark backgrounds.
    Dark,
}

impl ColorScheme {
    /// Reads the system's colour scheme; [`Light`](Self::Light) where the
    /// platform reports none. The colour scheme of
    /// [`SystemPreferences::detect`].
    pub fn detect() -> Self {
        crate::platform::preferences::detect().color_scheme
    }

    /// Returns `true` if this is the dark color scheme.
    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    /// Returns `true` if this is the light color scheme.
    pub fn is_light(self) -> bool {
        matches!(self, Self::Light)
    }

    /// Converts winit's window theme, as `WindowEvent::ThemeChanged` reports it.
    pub fn from_winit(theme: winit::window::Theme) -> Self {
        match theme {
            winit::window::Theme::Light => Self::Light,
            winit::window::Theme::Dark => Self::Dark,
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

/// Whether the user prefers reduced motion: CSS `prefers-reduced-motion`.
///
/// Presence and layout animation, shared elements and screen transitions
/// follow it: under [`Reduce`](Self::Reduce) they snap instead of animating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MotionPreference {
    /// Normal animations and transitions (default).
    #[default]
    NoPreference,
    /// Minimize or eliminate non-essential motion.
    Reduce,
}

impl MotionPreference {
    /// Reads the system's motion preference;
    /// [`NoPreference`](Self::NoPreference) where the platform reports none.
    /// The motion of [`SystemPreferences::detect`].
    pub fn detect() -> Self {
        crate::platform::preferences::detect().motion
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

/// Whether the user prefers reduced transparency: CSS
/// `prefers-reduced-transparency`.
///
/// Under [`Reduce`](Self::Reduce) every backdrop region draws its solid
/// fallback colour instead of blurring what lies behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TransparencyPreference {
    /// Translucent surfaces as designed (default).
    #[default]
    NoPreference,
    /// Opaque surfaces in place of translucent ones.
    Reduce,
}

impl TransparencyPreference {
    /// Returns `true` if the user prefers reduced transparency.
    pub fn prefers_reduced(self) -> bool {
        matches!(self, Self::Reduce)
    }
}

impl fmt::Display for TransparencyPreference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPreference => write!(f, "no-preference"),
            Self::Reduce => write!(f, "reduce"),
        }
    }
}

/// The contrast the user prefers: CSS `prefers-contrast`.
///
/// The engine draws nothing differently for it; themes and materials choose
/// their colours from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ContrastPreference {
    /// The design's own contrast (default).
    #[default]
    NoPreference,
    /// Higher contrast between colours.
    More,
    /// Lower contrast between colours.
    Less,
}

impl ContrastPreference {
    /// Returns `true` if the user prefers higher contrast.
    pub fn prefers_more(self) -> bool {
        matches!(self, Self::More)
    }
}

impl fmt::Display for ContrastPreference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPreference => write!(f, "no-preference"),
            Self::More => write!(f, "more"),
            Self::Less => write!(f, "less"),
        }
    }
}

/// The user's display preferences, one value per axis.
///
/// # Example
///
/// ```rust
/// use lumina::SystemPreferences;
///
/// let prefs = SystemPreferences::detect();
/// if prefs.motion.prefers_reduced() {
///     // Cross-fade instead of sliding.
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SystemPreferences {
    /// Light or dark.
    pub color_scheme: ColorScheme,
    /// Whether to reduce motion.
    pub motion: MotionPreference,
    /// Whether to reduce transparency.
    pub transparency: TransparencyPreference,
    /// More, less or the design's own contrast.
    pub contrast: ContrastPreference,
}

impl SystemPreferences {
    /// Reads every preference from the operating system or the browser. An
    /// axis the platform does not report reads as its default.
    ///
    /// Linux asks the XDG desktop portal over D-Bus and waits at most a
    /// quarter of a second for its answer; with no portal, or none that
    /// answers in time, every axis reads as its default. A
    /// [`Renderer`](crate::Renderer) reads once as it starts and follows
    /// changes from then on, so this is for code that draws without one.
    pub fn detect() -> Self {
        crate::platform::preferences::detect()
    }

    /// These preferences with each axis `overrides` sets replaced.
    #[must_use]
    pub fn with_overrides(self, overrides: PreferenceOverrides) -> Self {
        Self {
            color_scheme: overrides.color_scheme.unwrap_or(self.color_scheme),
            motion: overrides.motion.unwrap_or(self.motion),
            transparency: overrides.transparency.unwrap_or(self.transparency),
            contrast: overrides.contrast.unwrap_or(self.contrast),
        }
    }
}

/// Preferences an app sets over the system's: an in-app accessibility
/// setting, a test. An axis left `None` follows the system.
///
/// # Example
///
/// ```rust
/// use lumina::{PreferenceOverrides, SystemPreferences, TransparencyPreference};
///
/// let overrides = PreferenceOverrides {
///     transparency: Some(TransparencyPreference::Reduce),
///     ..PreferenceOverrides::default()
/// };
/// let prefs = SystemPreferences::default().with_overrides(overrides);
/// assert!(prefs.transparency.prefers_reduced());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PreferenceOverrides {
    /// The colour scheme, or `None` to follow the system.
    pub color_scheme: Option<ColorScheme>,
    /// The motion preference, or `None` to follow the system.
    pub motion: Option<MotionPreference>,
    /// The transparency preference, or `None` to follow the system.
    pub transparency: Option<TransparencyPreference>,
    /// The contrast preference, or `None` to follow the system.
    pub contrast: Option<ContrastPreference>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_SET: SystemPreferences = SystemPreferences {
        color_scheme: ColorScheme::Dark,
        motion: MotionPreference::Reduce,
        transparency: TransparencyPreference::Reduce,
        contrast: ContrastPreference::More,
    };

    #[test]
    fn defaults_are_no_preference_and_light() {
        let prefs = SystemPreferences::default();
        assert_eq!(prefs.color_scheme, ColorScheme::Light);
        assert!(!prefs.motion.prefers_reduced());
        assert!(!prefs.transparency.prefers_reduced());
        assert!(!prefs.contrast.prefers_more());
    }

    #[test]
    fn no_overrides_follow_the_system() {
        assert_eq!(
            ALL_SET.with_overrides(PreferenceOverrides::default()),
            ALL_SET
        );
    }

    #[test]
    fn each_override_replaces_only_its_own_axis() {
        let system = SystemPreferences::default();
        let cases = [
            (
                PreferenceOverrides {
                    color_scheme: Some(ColorScheme::Dark),
                    ..Default::default()
                },
                SystemPreferences {
                    color_scheme: ColorScheme::Dark,
                    ..system
                },
            ),
            (
                PreferenceOverrides {
                    motion: Some(MotionPreference::Reduce),
                    ..Default::default()
                },
                SystemPreferences {
                    motion: MotionPreference::Reduce,
                    ..system
                },
            ),
            (
                PreferenceOverrides {
                    transparency: Some(TransparencyPreference::Reduce),
                    ..Default::default()
                },
                SystemPreferences {
                    transparency: TransparencyPreference::Reduce,
                    ..system
                },
            ),
            (
                PreferenceOverrides {
                    contrast: Some(ContrastPreference::Less),
                    ..Default::default()
                },
                SystemPreferences {
                    contrast: ContrastPreference::Less,
                    ..system
                },
            ),
        ];
        for (overrides, expected) in cases {
            assert_eq!(system.with_overrides(overrides), expected, "{overrides:?}");
        }
    }

    #[test]
    fn an_override_can_restore_the_default_over_a_set_system_value() {
        let overrides = PreferenceOverrides {
            color_scheme: Some(ColorScheme::Light),
            motion: Some(MotionPreference::NoPreference),
            transparency: Some(TransparencyPreference::NoPreference),
            contrast: Some(ContrastPreference::NoPreference),
        };
        assert_eq!(
            ALL_SET.with_overrides(overrides),
            SystemPreferences::default()
        );
    }

    #[test]
    fn display_uses_the_css_keywords() {
        assert_eq!(ColorScheme::Dark.to_string(), "dark");
        assert_eq!(MotionPreference::Reduce.to_string(), "reduce");
        assert_eq!(
            TransparencyPreference::NoPreference.to_string(),
            "no-preference"
        );
        assert_eq!(ContrastPreference::More.to_string(), "more");
        assert_eq!(ContrastPreference::Less.to_string(), "less");
    }

    #[test]
    fn winit_themes_map_to_their_schemes() {
        assert_eq!(
            ColorScheme::from_winit(winit::window::Theme::Dark),
            ColorScheme::Dark
        );
        assert_eq!(
            ColorScheme::from_winit(winit::window::Theme::Light),
            ColorScheme::Light
        );
    }
}
