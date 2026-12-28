//! The user's display preferences: colour scheme, motion, transparency,
//! contrast, text scale, and system accent colour.
//!
//! [`SystemPreferences::detect`] reads them from the operating system or the
//! browser. A [`Renderer`](crate::Renderer) holds the effective preferences,
//! the system's with any [`PreferenceOverrides`] applied over them, and acts
//! on them: every tree it lays out takes its motion preference, and every
//! backdrop it draws follows its transparency preference. A headless context
//! takes its preferences from its configuration and never reads the machine
//! it runs on, so a test renders the same everywhere.

use std::fmt;

use crate::api::Color;

/// Smallest text scale factor accepted by [`SystemPreferences`] and
/// [`TypeScale::scaled`](crate::TypeScale::scaled).
pub const MIN_TEXT_SCALE: f32 = 0.5;

/// Largest text scale factor accepted by [`SystemPreferences`] and
/// [`TypeScale::scaled`](crate::TypeScale::scaled).
pub const MAX_TEXT_SCALE: f32 = 4.0;

/// Sanitizes a text scale factor: non-finite or non-positive values fall back
/// to `1.0`; finite positive values are clamped to
/// `[MIN_TEXT_SCALE, MAX_TEXT_SCALE]`.
pub(crate) const fn sanitize_text_scale(scale: f32) -> f32 {
    if !scale.is_finite() || scale <= 0.0 {
        1.0
    } else if scale < MIN_TEXT_SCALE {
        MIN_TEXT_SCALE
    } else if scale > MAX_TEXT_SCALE {
        MAX_TEXT_SCALE
    } else {
        scale
    }
}

/// Drops a color whose channels are non-finite so equality comparisons remain
/// deterministic and never trigger spurious preference changes.
pub(crate) const fn sanitize_accent_color(color: Option<Color>) -> Option<Color> {
    match color {
        Some(c)
            if c.linear_r().is_finite()
                && c.linear_g().is_finite()
                && c.linear_b().is_finite()
                && c.alpha().is_finite() =>
        {
            Some(c)
        }
        _ => None,
    }
}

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
/// use lumina::{ColorScheme, SystemPreferences};
///
/// let prefs = SystemPreferences::detect();
/// if prefs.motion.prefers_reduced() {
///     // Cross-fade instead of sliding.
/// }
///
/// let custom = SystemPreferences::new()
///     .with_color_scheme(ColorScheme::Dark)
///     .with_text_scale(1.25);
/// assert_eq!(custom.text_scale, 1.25);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SystemPreferences {
    /// Light or dark.
    pub color_scheme: ColorScheme,
    /// Whether to reduce motion.
    pub motion: MotionPreference,
    /// Whether to reduce transparency.
    pub transparency: TransparencyPreference,
    /// More, less or the design's own contrast.
    pub contrast: ContrastPreference,
    /// The user's preferred text scale factor (`1.0` at default size, clamped
    /// to `[MIN_TEXT_SCALE, MAX_TEXT_SCALE]`).
    pub text_scale: f32,
    /// The operating system's accent colour in sRGB, or `None` where the
    /// platform reports none.
    pub accent_color: Option<Color>,
}

impl Default for SystemPreferences {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemPreferences {
    /// Creates preferences with every axis at its default (`Light`, no
    /// preference for motion, transparency, or contrast, `text_scale: 1.0`,
    /// and `accent_color: None`).
    pub const fn new() -> Self {
        Self {
            color_scheme: ColorScheme::Light,
            motion: MotionPreference::NoPreference,
            transparency: TransparencyPreference::NoPreference,
            contrast: ContrastPreference::NoPreference,
            text_scale: 1.0,
            accent_color: None,
        }
    }

    /// Returns these preferences with `color_scheme` set.
    #[must_use]
    pub const fn with_color_scheme(mut self, color_scheme: ColorScheme) -> Self {
        self.color_scheme = color_scheme;
        self
    }

    /// Returns these preferences with `motion` set.
    #[must_use]
    pub const fn with_motion(mut self, motion: MotionPreference) -> Self {
        self.motion = motion;
        self
    }

    /// Returns these preferences with `transparency` set.
    #[must_use]
    pub const fn with_transparency(mut self, transparency: TransparencyPreference) -> Self {
        self.transparency = transparency;
        self
    }

    /// Returns these preferences with `contrast` set.
    #[must_use]
    pub const fn with_contrast(mut self, contrast: ContrastPreference) -> Self {
        self.contrast = contrast;
        self
    }

    /// Returns these preferences with `text_scale` set.
    ///
    /// Non-finite or non-positive values fall back to `1.0`; finite positive
    /// values are clamped to `[MIN_TEXT_SCALE, MAX_TEXT_SCALE]`.
    #[must_use]
    pub const fn with_text_scale(mut self, text_scale: f32) -> Self {
        self.text_scale = sanitize_text_scale(text_scale);
        self
    }

    /// Returns these preferences with `accent_color` set.
    ///
    /// Colors with non-finite channels are normalized to `None`.
    #[must_use]
    pub const fn with_accent_color(mut self, accent_color: Option<Color>) -> Self {
        self.accent_color = sanitize_accent_color(accent_color);
        self
    }

    /// Normalizes `text_scale` and `accent_color` in case fields were mutated
    /// directly with non-finite or out-of-range values.
    pub(crate) const fn sanitized(mut self) -> Self {
        self.text_scale = sanitize_text_scale(self.text_scale);
        self.accent_color = sanitize_accent_color(self.accent_color);
        self
    }

    /// Reads every preference from the operating system or the browser. An
    /// axis the platform does not report reads as its default.
    ///
    /// Linux asks the XDG desktop portal over D-Bus and waits at most a
    /// quarter of a second for its answer; with no portal, or none that
    /// answers in time, every axis reads as its default. A
    /// [`Renderer`](crate::Renderer) reads once as it starts and follows
    /// changes from then on, so this is for code that draws without one.
    pub fn detect() -> Self {
        crate::platform::preferences::detect().sanitized()
    }

    /// These preferences with each axis `overrides` sets replaced.
    #[must_use]
    pub fn with_overrides(self, overrides: PreferenceOverrides) -> Self {
        Self {
            color_scheme: overrides.color_scheme.unwrap_or(self.color_scheme),
            motion: overrides.motion.unwrap_or(self.motion),
            transparency: overrides.transparency.unwrap_or(self.transparency),
            contrast: overrides.contrast.unwrap_or(self.contrast),
            text_scale: sanitize_text_scale(overrides.text_scale.unwrap_or(self.text_scale)),
            accent_color: sanitize_accent_color(
                overrides.accent_color.unwrap_or(self.accent_color),
            ),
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
/// let overrides = PreferenceOverrides::new()
///     .with_transparency(TransparencyPreference::Reduce)
///     .with_text_scale(1.5);
/// let prefs = SystemPreferences::default().with_overrides(overrides);
/// assert!(prefs.transparency.prefers_reduced());
/// assert_eq!(prefs.text_scale, 1.5);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct PreferenceOverrides {
    /// The colour scheme, or `None` to follow the system.
    pub color_scheme: Option<ColorScheme>,
    /// The motion preference, or `None` to follow the system.
    pub motion: Option<MotionPreference>,
    /// The transparency preference, or `None` to follow the system.
    pub transparency: Option<TransparencyPreference>,
    /// The contrast preference, or `None` to follow the system.
    pub contrast: Option<ContrastPreference>,
    /// The text scale factor, or `None` to follow the system.
    pub text_scale: Option<f32>,
    /// The accent colour override: `None` follows the system,
    /// `Some(Some(color))` pins `color`, and `Some(None)` clears any
    /// OS-reported accent back to `None` (the theme's own default).
    pub accent_color: Option<Option<Color>>,
}

impl PreferenceOverrides {
    /// Creates empty overrides where every axis follows the system.
    pub const fn new() -> Self {
        Self {
            color_scheme: None,
            motion: None,
            transparency: None,
            contrast: None,
            text_scale: None,
            accent_color: None,
        }
    }

    /// Overrides the colour scheme.
    #[must_use]
    pub const fn with_color_scheme(mut self, color_scheme: ColorScheme) -> Self {
        self.color_scheme = Some(color_scheme);
        self
    }

    /// Overrides the motion preference.
    #[must_use]
    pub const fn with_motion(mut self, motion: MotionPreference) -> Self {
        self.motion = Some(motion);
        self
    }

    /// Overrides the transparency preference.
    #[must_use]
    pub const fn with_transparency(mut self, transparency: TransparencyPreference) -> Self {
        self.transparency = Some(transparency);
        self
    }

    /// Overrides the contrast preference.
    #[must_use]
    pub const fn with_contrast(mut self, contrast: ContrastPreference) -> Self {
        self.contrast = Some(contrast);
        self
    }

    /// Overrides the text scale factor.
    ///
    /// Non-finite or non-positive values fall back to `1.0`; finite positive
    /// values are clamped to `[MIN_TEXT_SCALE, MAX_TEXT_SCALE]`.
    #[must_use]
    pub const fn with_text_scale(mut self, text_scale: f32) -> Self {
        self.text_scale = Some(sanitize_text_scale(text_scale));
        self
    }

    /// Overrides the accent colour with `accent_color`.
    ///
    /// Colors with non-finite channels are normalized to `Some(None)`.
    #[must_use]
    pub const fn with_accent_color(mut self, accent_color: Color) -> Self {
        self.accent_color = Some(sanitize_accent_color(Some(accent_color)));
        self
    }

    /// Overrides any OS-reported accent colour back to `None` (the theme's own
    /// default accent). To stop overriding and follow the system again, set
    /// `self.accent_color = None`.
    #[must_use]
    pub const fn clear_accent_color(mut self) -> Self {
        self.accent_color = Some(None);
        self
    }

    /// Normalizes `text_scale` and `accent_color` in case fields were mutated
    /// directly with non-finite or out-of-range values.
    pub(crate) const fn sanitized(mut self) -> Self {
        if let Some(scale) = self.text_scale {
            self.text_scale = Some(sanitize_text_scale(scale));
        }
        if let Some(accent) = self.accent_color {
            self.accent_color = Some(sanitize_accent_color(accent));
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCENT: Color = Color::hex(0x007AFF);
    const ALT_ACCENT: Color = Color::hex(0xE11D48);

    const ALL_SET: SystemPreferences = SystemPreferences::new()
        .with_color_scheme(ColorScheme::Dark)
        .with_motion(MotionPreference::Reduce)
        .with_transparency(TransparencyPreference::Reduce)
        .with_contrast(ContrastPreference::More)
        .with_text_scale(1.5)
        .with_accent_color(Some(ACCENT));

    #[test]
    fn defaults_are_no_preference_and_light() {
        let prefs = SystemPreferences::default();
        assert_eq!(prefs, SystemPreferences::new());
        assert_eq!(prefs.color_scheme, ColorScheme::Light);
        assert!(!prefs.motion.prefers_reduced());
        assert!(!prefs.transparency.prefers_reduced());
        assert!(!prefs.contrast.prefers_more());
        assert_eq!(prefs.text_scale, 1.0);
        assert_eq!(prefs.accent_color, None);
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
                PreferenceOverrides::new().with_color_scheme(ColorScheme::Dark),
                system.with_color_scheme(ColorScheme::Dark),
            ),
            (
                PreferenceOverrides::new().with_motion(MotionPreference::Reduce),
                system.with_motion(MotionPreference::Reduce),
            ),
            (
                PreferenceOverrides::new().with_transparency(TransparencyPreference::Reduce),
                system.with_transparency(TransparencyPreference::Reduce),
            ),
            (
                PreferenceOverrides::new().with_contrast(ContrastPreference::Less),
                system.with_contrast(ContrastPreference::Less),
            ),
            (
                PreferenceOverrides::new().with_text_scale(1.75),
                system.with_text_scale(1.75),
            ),
            (
                PreferenceOverrides::new().with_accent_color(ALT_ACCENT),
                system.with_accent_color(Some(ALT_ACCENT)),
            ),
        ];
        for (overrides, expected) in cases {
            assert_eq!(system.with_overrides(overrides), expected, "{overrides:?}");
        }
    }

    #[test]
    fn an_override_can_restore_the_default_over_a_set_system_value() {
        let overrides = PreferenceOverrides::new()
            .with_color_scheme(ColorScheme::Light)
            .with_motion(MotionPreference::NoPreference)
            .with_transparency(TransparencyPreference::NoPreference)
            .with_contrast(ContrastPreference::NoPreference)
            .with_text_scale(1.0)
            .clear_accent_color();
        assert_eq!(
            ALL_SET.with_overrides(overrides),
            SystemPreferences::default()
        );
    }

    #[test]
    fn text_scale_clamps_to_bounds_and_sanitizes_invalid_values() {
        assert_eq!(
            SystemPreferences::new().with_text_scale(0.1).text_scale,
            MIN_TEXT_SCALE
        );
        assert_eq!(
            SystemPreferences::new().with_text_scale(10.0).text_scale,
            MAX_TEXT_SCALE
        );
        for invalid in [0.0, -1.5, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                SystemPreferences::new().with_text_scale(invalid).text_scale,
                1.0,
                "{invalid}"
            );
            assert_eq!(
                PreferenceOverrides::new()
                    .with_text_scale(invalid)
                    .text_scale,
                Some(1.0),
                "{invalid}"
            );
        }

        // Direct field mutation with invalid values is sanitized by with_overrides.
        let mut raw = SystemPreferences::new();
        raw.text_scale = f32::NAN;
        assert_eq!(
            raw.with_overrides(PreferenceOverrides::default())
                .text_scale,
            1.0
        );
        let mut raw_override = PreferenceOverrides::new();
        raw_override.text_scale = Some(MAX_TEXT_SCALE + 2.0);
        assert_eq!(
            SystemPreferences::default()
                .with_overrides(raw_override)
                .text_scale,
            MAX_TEXT_SCALE
        );
    }

    #[test]
    fn non_finite_accent_color_is_sanitized_to_none() {
        let nan_color = Color::linear(f32::NAN, 0.5, 0.5, 1.0);
        assert_eq!(
            SystemPreferences::new()
                .with_accent_color(Some(nan_color))
                .accent_color,
            None
        );
        assert_eq!(
            PreferenceOverrides::new()
                .with_accent_color(nan_color)
                .accent_color,
            Some(None)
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
